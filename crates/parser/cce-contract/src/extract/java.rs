//! Java / Kotlin semantic extraction.
//!
//! The extractor is intentionally tolerant: it reports what it can prove from
//! syntax and leaves framework joins to the project resolver.

use std::sync::LazyLock;

use cce_types::{Confidence, Span};
use regex::Regex;

use crate::facts::{
    ChannelFact, FactBatch, FactKind, FactPayload, FieldFact, RouteFact, SemanticConfig,
    SemanticFact, TypeFact,
};
use crate::util::{
    AnnotationSpan, LineIndex, annotations_are_adjacent, annotations_before, enclosing_brace_depth,
    find_matching, quoted_literals, scan_annotations, simple_name, split_generics, strip_comments,
};

static TYPE_DECL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(class|interface|enum|record)\s+([A-Za-z_$][A-Za-z0-9_$]*)")
        .expect("type declaration pattern is valid")
});

static PACKAGE_DECL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^[ \t]*package[ \t]+([A-Za-z_$][A-Za-z0-9_$.]*)[ \t]*;")
        .expect("package declaration pattern is valid")
});

static METHOD_DECL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?m)^[ \t]*(?:(?:public|private|protected|static|final|abstract|synchronized|default|native|strictfp|override)[ \t]+)*([A-Za-z_$][A-Za-z0-9_$<>\[\],.?]*)[ \t]+([A-Za-z_$][A-Za-z0-9_$]*)[ \t]*\(([^)]*)\)[ \t]*(?:throws[^{]+)?\{",
    )
    .expect("method declaration pattern is valid")
});

static FIELD_DECL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?m)^[ \t]*(?:(?:private|protected|public|static|final|transient|volatile|readonly)[ \t]+)*([A-Za-z_$][A-Za-z0-9_$<>\[\],.?]*)[ \t]+([A-Za-z_$][A-Za-z0-9_$]*)[ \t]*(?:=[^;\n]*)?;",
    )
    .expect("field declaration pattern is valid")
});

static EXTENDS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)\bextends\s+([^{]+)").expect("extends pattern is valid"));

static IMPLEMENTS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)\bimplements\s+([^{]+)").expect("implements pattern is valid")
});

static REQUEST_METHOD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"RequestMethod\.([A-Z]+)").expect("request method pattern is valid")
});

static REQUEST_BODY_PARAM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"@RequestBody(?:\([^)]*\))?\s+([A-Za-z_$][A-Za-z0-9_$<>\[\],.?]*)")
        .expect("request body parameter pattern is valid")
});

static MQ_EXCHANGE_SEND: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?:convertAndSend|sendAndReceive|convertSendAndReceive)\s*\(\s*"([^"]+)""#)
        .expect("rabbit send pattern is valid")
});

static MQ_TOPIC_SEND: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?:syncSend|asyncSend|sendOneWay|send)\s*\(\s*"([^"]+)""#)
        .expect("topic send pattern is valid")
});

const MAPPING_ANNOTATIONS: &[&str] = &[
    "RequestMapping",
    "GetMapping",
    "PostMapping",
    "PutMapping",
    "DeleteMapping",
    "PatchMapping",
];

/// Extract semantic facts from one Java or Kotlin source file.
pub fn extract(source: &str, file: &str, config: &SemanticConfig, batch: &mut FactBatch) {
    let clean = strip_comments(source);
    let index = LineIndex::new(source);
    let annotations = scan_annotations(&clean);
    let package = PACKAGE_DECL
        .captures(&clean)
        .and_then(|captures| captures.get(1))
        .map(|m| m.as_str().to_string());
    let bytes = clean.as_bytes();
    let mut cursor = 0usize;
    while let Some(found) = TYPE_DECL.captures_at(&clean, cursor) {
        let Some(whole) = found.get(0) else {
            continue;
        };
        let type_kind = found.get(1).map(|m| m.as_str()).unwrap_or("class");
        let name = found.get(2).map(|m| m.as_str()).unwrap_or("");
        cursor = whole.end().max(cursor + 1);
        if name.is_empty() {
            continue;
        }
        let Some(open_brace) = clean[whole.end()..].find('{').map(|pos| whole.end() + pos) else {
            continue;
        };
        let Some(close_brace) = find_matching(&clean, open_brace, b'{', b'}') else {
            continue;
        };
        let header = &clean[whole.end()..open_brace];
        let attached = annotations_before(&annotations, whole.start(), 800);
        let class_annotations = if annotations_are_adjacent(&clean, &attached, whole.start()) {
            attached
        } else {
            Vec::new()
        };
        let table_name = annotation_string_arg(&class_annotations, "TableName");
        let mut fact = TypeFact {
            name: name.to_string(),
            qualified_name: package.as_ref().map(|package| format!("{package}.{name}")),
            type_kind: type_kind.to_string(),
            super_types: parse_super_types(header),
            generic_args: Vec::new(),
            annotations: class_annotations
                .iter()
                .map(|annotation| annotation.name.clone())
                .collect(),
            table_name: table_name.clone(),
        };
        if let Some(extends) = EXTENDS.captures(header) {
            let (base, args) = split_generics(extends.get(1).map(|m| m.as_str()).unwrap_or(""));
            if !args.is_empty() {
                fact.generic_args = args;
                fact.super_types.retain(|super_type| super_type != &base);
                fact.super_types.push(base);
            }
        } else if let Some(colon) = header.find(':') {
            let kt_supers = header[colon + 1..].split(',');
            for super_type in kt_supers {
                let cleaned = super_type.trim().trim_end_matches('(').trim();
                if !cleaned.is_empty() && !cleaned.contains('=') {
                    fact.super_types.push(cleaned.to_string());
                }
            }
        }
        batch.push(SemanticFact::new(
            format!("type:{file}:{name}"),
            FactKind::Type,
            file,
            index.span(whole.start(), close_brace + 1),
            Confidence::Extracted,
            FactPayload::Type(fact),
        ));

        if class_has_mapping(&class_annotations) {
            if let Some(route) = route_fact(name, "", true, &class_annotations, config) {
                batch.push(SemanticFact::new(
                    format!("route:{file}:{name}::class"),
                    FactKind::Route,
                    file,
                    index.span(whole.start(), open_brace),
                    Confidence::Extracted,
                    FactPayload::Route(route),
                ));
            }
        }

        let class_depth = enclosing_brace_depth(&clean, open_brace);
        extract_methods(
            &clean,
            file,
            name,
            &annotations,
            config,
            class_depth,
            open_brace,
            close_brace,
            &index,
            batch,
        );
        extract_fields(
            &clean,
            file,
            name,
            &annotations,
            class_depth,
            open_brace,
            close_brace,
            &index,
            batch,
        );

        cursor = close_brace.saturating_add(1);
        if cursor >= bytes.len() {
            break;
        }
    }
}

fn parse_super_types(header: &str) -> Vec<String> {
    let mut out = Vec::new();
    for pattern in [&*EXTENDS, &*IMPLEMENTS] {
        if let Some(captures) = pattern.captures(header) {
            for part in captures.get(1).map(|m| m.as_str()).unwrap_or("").split(',') {
                let (base, _) = split_generics(part);
                let base = base.trim();
                if !base.is_empty() && !base.contains('=') {
                    out.push(base.to_string());
                }
            }
        }
    }
    out
}

fn extract_methods(
    clean: &str,
    file: &str,
    owner: &str,
    annotations: &[AnnotationSpan],
    config: &SemanticConfig,
    class_depth: usize,
    body_start: usize,
    body_end: usize,
    index: &LineIndex,
    batch: &mut FactBatch,
) {
    for found in METHOD_DECL.captures_iter(clean) {
        let Some(whole) = found.get(0) else {
            continue;
        };
        if whole.start() <= body_start || whole.start() >= body_end {
            continue;
        }
        if enclosing_brace_depth(clean, whole.start()) != class_depth + 1 {
            continue;
        }
        let Some(name_match) = found.get(2) else {
            continue;
        };
        let method_name = name_match.as_str();
        if matches!(
            method_name,
            "if" | "for" | "while" | "switch" | "catch" | "synchronized" | "return" | "new"
        ) {
            continue;
        }
        let attached = annotations_before(annotations, whole.start(), 600);
        let method_annotations = if annotations_are_adjacent(clean, &attached, whole.start()) {
            attached
        } else {
            Vec::new()
        };
        let Some(open_brace) = whole.as_str().rfind('{').map(|pos| whole.start() + pos) else {
            continue;
        };
        let end = find_matching(clean, open_brace, b'{', b'}')
            .map(|close| close + 1)
            .unwrap_or(whole.end());
        let span: Span = index.span(whole.start(), end);
        let mut emitted = false;
        if class_has_mapping(&method_annotations) {
            if let Some(mut route) =
                route_fact(owner, method_name, false, &method_annotations, config)
            {
                route.request_type = request_body_type(&clean[name_match.end()..open_brace]);
                route.response_type = found
                    .get(1)
                    .and_then(|return_type| contract_type_name(return_type.as_str()));
                batch.push(SemanticFact::new(
                    format!("route:{file}:{owner}::{method_name}"),
                    FactKind::Route,
                    file,
                    span,
                    Confidence::Extracted,
                    FactPayload::Route(route),
                ));
                emitted = true;
            }
        }
        let body = &clean[open_brace..end.max(open_brace)];
        let channels = channel_facts(owner, method_name, &method_annotations, body);
        for (position, channel) in channels.into_iter().enumerate() {
            batch.push(SemanticFact::new(
                format!(
                    "channel:{file}:{owner}::{method_name}:{}:{position}",
                    channel.channel_kind
                ),
                FactKind::Channel,
                file,
                span.clone(),
                Confidence::Extracted,
                FactPayload::Channel(channel),
            ));
            emitted = true;
        }
        if !emitted {
            continue;
        }
    }
}

/// Channel facts declared or implied by one handler method.
///
/// Cache annotations name a cache, message listener annotations name a
/// subscription, and common template sends name the exchange or topic they
/// publish to. Sends are a heuristic: the literal is read from the call site,
/// not from the broker configuration.
fn channel_facts(
    owner: &str,
    method: &str,
    annotations: &[AnnotationSpan],
    body: &str,
) -> Vec<ChannelFact> {
    let mut out = Vec::new();
    for annotation in annotations {
        let name = simple_name(&annotation.name);
        let detail = match name {
            "Cacheable" => "read",
            "CachePut" => "write",
            "CacheEvict" => "evict",
            "RabbitListener" | "KafkaListener" | "JmsListener" | "RocketMQMessageListener" => {
                "consume"
            }
            _ => continue,
        };
        let Some(args) = annotation.args.as_deref() else {
            continue;
        };
        for key in quoted_literals(args) {
            let key = key.trim();
            if key.is_empty() || key.contains('#') {
                continue;
            }
            let channel_kind = if detail == "consume" { "mq" } else { "cache" };
            out.push(ChannelFact {
                channel_kind: channel_kind.to_string(),
                key: key.to_string(),
                owner: owner.to_string(),
                method: method.to_string(),
                detail: Some(detail.to_string()),
            });
        }
    }
    for pattern in [&*MQ_EXCHANGE_SEND, &*MQ_TOPIC_SEND] {
        if let Some(captures) = pattern.captures(body) {
            if let Some(key) = captures.get(1) {
                let key = key.as_str().trim();
                if !key.is_empty() {
                    out.push(ChannelFact {
                        channel_kind: "mq".to_string(),
                        key: key.to_string(),
                        owner: owner.to_string(),
                        method: method.to_string(),
                        detail: Some("publish".to_string()),
                    });
                }
            }
        }
    }
    out
}

/// Request body type declared on a handler signature.
fn request_body_type(params: &str) -> Option<String> {
    REQUEST_BODY_PARAM
        .captures(params)
        .and_then(|captures| captures.get(1))
        .and_then(|matched| contract_type_name(matched.as_str()))
}

/// Resolve a declared Java type to the contract type it carries.
///
/// Container wrappers are unwrapped to their first type argument; primitives,
/// strings and JDK value types never participate in contract edges.
fn contract_type_name(raw: &str) -> Option<String> {
    const IGNORED: &[&str] = &[
        "void",
        "String",
        "CharSequence",
        "Object",
        "Integer",
        "int",
        "Long",
        "long",
        "Short",
        "short",
        "Byte",
        "byte",
        "Boolean",
        "boolean",
        "Double",
        "double",
        "Float",
        "float",
        "BigDecimal",
        "BigInteger",
        "Date",
        "LocalDate",
        "LocalDateTime",
        "Instant",
        "UUID",
    ];
    const CONTAINERS: &[&str] = &[
        "List",
        "Set",
        "Collection",
        "Iterable",
        "Optional",
        "Page",
        "Slice",
        "ResponseEntity",
        "HttpEntity",
        "Result",
        "CommonResult",
        "AjaxResult",
        "R",
    ];
    let (raw_base, args) = split_generics(raw);
    let base = raw_base
        .trim()
        .trim_start_matches("? extends ")
        .trim_end_matches("[]")
        .trim();
    if base.is_empty() {
        return None;
    }
    if CONTAINERS.contains(&base) {
        return args.iter().find_map(|arg| contract_type_name(arg));
    }
    let simple = base.rsplit('.').next().unwrap_or(base).trim();
    if simple.is_empty() || IGNORED.contains(&simple) {
        return None;
    }
    Some(simple.to_string())
}

fn extract_fields(
    clean: &str,
    file: &str,
    owner: &str,
    annotations: &[AnnotationSpan],
    class_depth: usize,
    body_start: usize,
    body_end: usize,
    index: &LineIndex,
    batch: &mut FactBatch,
) {
    for found in FIELD_DECL.captures_iter(clean) {
        let Some(whole) = found.get(0) else {
            continue;
        };
        if whole.start() <= body_start || whole.start() >= body_end {
            continue;
        }
        if enclosing_brace_depth(clean, whole.start()) != class_depth + 1 {
            continue;
        }
        let Some(type_match) = found.get(1) else {
            continue;
        };
        let Some(name_match) = found.get(2) else {
            continue;
        };
        let name = name_match.as_str();
        if matches!(name, "return" | "throw" | "new" | "package" | "import") {
            continue;
        }
        let attached = annotations_before(annotations, whole.start(), 400);
        let field_annotations = if annotations_are_adjacent(clean, &attached, whole.start()) {
            attached
        } else {
            Vec::new()
        };
        let (type_name, generic_args) = split_generics(type_match.as_str());
        let required = field_annotations.iter().any(|annotation| {
            matches!(
                simple_name(&annotation.name),
                "NotNull" | "NotBlank" | "NotEmpty"
            )
        });
        let transient = field_annotations.iter().any(|annotation| {
            let name = simple_name(&annotation.name);
            name == "Transient"
                || (name == "TableField"
                    && annotation
                        .args
                        .as_deref()
                        .is_some_and(|args| args.contains("exist") && args.contains("false")))
        });
        let serialized_name = annotation_string_arg(&field_annotations, "JsonProperty");
        batch.push(SemanticFact::new(
            format!("field:{file}:{owner}.{name}"),
            FactKind::Field,
            file,
            index.span(whole.start(), whole.end()),
            Confidence::Extracted,
            FactPayload::Field(FieldFact {
                owner: owner.to_string(),
                name: name.to_string(),
                type_name,
                generic_args,
                required,
                persistent: !transient,
                serialized_name,
            }),
        ));
    }
}

fn class_has_mapping(annotations: &[AnnotationSpan]) -> bool {
    annotations
        .iter()
        .any(|annotation| MAPPING_ANNOTATIONS.contains(&simple_name(&annotation.name)))
}

fn route_fact(
    owner: &str,
    method: &str,
    class_level: bool,
    annotations: &[AnnotationSpan],
    config: &SemanticConfig,
) -> Option<RouteFact> {
    let mapping = annotations
        .iter()
        .rev()
        .find(|annotation| MAPPING_ANNOTATIONS.contains(&simple_name(&annotation.name)))?;
    let simple = simple_name(&mapping.name).to_string();
    let mut http_methods = match simple.as_str() {
        "GetMapping" => vec!["GET".to_string()],
        "PostMapping" => vec!["POST".to_string()],
        "PutMapping" => vec!["PUT".to_string()],
        "DeleteMapping" => vec!["DELETE".to_string()],
        "PatchMapping" => vec!["PATCH".to_string()],
        _ => Vec::new(),
    };
    let mut paths = Vec::new();
    if let Some(args) = mapping.args.as_deref() {
        paths = annotation_paths(args);
        if http_methods.is_empty() {
            http_methods = REQUEST_METHOD
                .captures_iter(args)
                .filter_map(|captures| captures.get(1).map(|m| m.as_str().to_string()))
                .collect();
        }
    }
    if paths.is_empty() {
        paths.push(String::new());
    }
    Some(RouteFact {
        owner: owner.to_string(),
        method: method.to_string(),
        class_level,
        http_methods,
        paths,
        annotations: vec![simple],
        context_path: config.context_path.clone(),
        request_type: None,
        response_type: None,
    })
}

/// Route paths declared by a mapping annotation.
///
/// Only the positional argument and the `value` / `path` attributes carry
/// paths; `consumes`, `produces`, `headers` and `params` never do, so their
/// media-type literals must not become route segments.
fn annotation_paths(args: &str) -> Vec<String> {
    let inner = args
        .trim()
        .strip_prefix('(')
        .and_then(|rest| rest.strip_suffix(')'))
        .unwrap_or(args);
    let mut paths = Vec::new();
    for segment in split_top_level(inner) {
        let value = match segment.split_once('=') {
            Some((key, value)) => {
                let key = key.trim();
                if key != "value" && key != "path" {
                    continue;
                }
                value
            }
            None => segment,
        };
        for literal in quoted_literals(value) {
            let literal = literal.trim();
            if literal.is_empty() {
                continue;
            }
            let normalized = if literal.starts_with('/') {
                literal.to_string()
            } else {
                format!("/{literal}")
            };
            if !paths.contains(&normalized) {
                paths.push(normalized);
            }
        }
    }
    paths
}

/// Split annotation arguments on top-level commas, ignoring commas inside
/// string literals and nested brackets.
fn split_top_level(raw: &str) -> Vec<&str> {
    let bytes = raw.as_bytes();
    let mut segments = Vec::new();
    let mut start = 0usize;
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut index = 0usize;
    while index < bytes.len() {
        let byte = bytes[index];
        if let Some(active) = quote {
            if byte == b'\\' {
                index += 2;
                continue;
            }
            if byte == active {
                quote = None;
            }
        } else {
            match byte {
                b'"' | b'\'' => quote = Some(byte),
                b'{' | b'(' | b'[' => depth += 1,
                b'}' | b')' | b']' => depth = depth.saturating_sub(1),
                b',' if depth == 0 => {
                    segments.push(&raw[start..index]);
                    start = index + 1;
                }
                _ => {}
            }
        }
        index += 1;
    }
    if start < raw.len() {
        segments.push(&raw[start..]);
    }
    segments
}

fn annotation_string_arg(annotations: &[AnnotationSpan], simple: &str) -> Option<String> {
    annotations
        .iter()
        .find(|annotation| simple_name(&annotation.name) == simple)
        .and_then(|annotation| annotation.args.as_deref())
        .and_then(|args| quoted_literals(args).into_iter().next())
}
