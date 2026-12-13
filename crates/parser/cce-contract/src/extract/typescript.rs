//! TypeScript / Vue semantic extraction.
//!
//! Covers response interfaces, request generics and template field access. The
//! resolver joins these facts against backend DTOs.

use std::sync::LazyLock;

use cce_types::Confidence;
use regex::Regex;

use crate::facts::{
    FactBatch, FactKind, FactPayload, FieldFact, HttpCallFact, SemanticFact, TypeFact, UiFieldFact,
};
use crate::util::{LineIndex, find_matching, split_generics};

static INTERFACE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:export\s+)?interface\s+([A-Za-z_$][A-Za-z0-9_$]*)")
        .expect("interface pattern is valid")
});

static TYPE_ALIAS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:export\s+)?type\s+([A-Za-z_$][A-Za-z0-9_$]*)\s*=\s*")
        .expect("type alias pattern is valid")
});

static FIELD_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^[ \t]*([A-Za-z_$][A-Za-z0-9_$]*)(\?)?[ \t]*:[ \t]*([^;,\n]+)")
        .expect("field line pattern is valid")
});

static GENERIC_REQUEST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"\b(?:request|axios|http|fetch)\s*<\s*([^<>]+(?:<[^<>]*>)?[^<>]*)\s*>\s*\(\s*[`'"]([^`'"]+)"#)
        .expect("generic request pattern is valid")
});

static VERB_REQUEST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"\.(get|post|put|delete|patch)\s*(?:<\s*([^<>]+(?:<[^<>]*>)?[^<>]*)\s*>)?\s*\(\s*[`'"]([^`'"]+)"#)
        .expect("verb request pattern is valid")
});

static V_MODEL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"v-model(?::[\w.-]+)?\s*=\s*"([^"]+)""#).expect("v-model pattern is valid")
});

static PROP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?::)?prop\s*=\s*"([^"]+)""#).expect("prop pattern is valid"));

static INTERPOLATION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{\{([^}]+)\}\}").expect("interpolation pattern is valid"));

static SCOPE_ROW: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\bscope\.row\.([A-Za-z_$][A-Za-z0-9_$]*)").expect("scope row pattern is valid")
});

/// Extract semantic facts from a TypeScript, JavaScript, Vue or JSX file.
pub fn extract(source: &str, file: &str, batch: &mut FactBatch) {
    let index = LineIndex::new(source);
    extract_interfaces(source, file, &index, batch);
    extract_type_aliases(source, file, &index, batch);
    extract_http_calls(source, file, &index, batch);
    extract_ui_fields(source, file, &index, batch);
}

fn extract_interfaces(source: &str, file: &str, index: &LineIndex, batch: &mut FactBatch) {
    let mut cursor = 0usize;
    while let Some(found) = INTERFACE.find_at(source, cursor) {
        let name = found
            .as_str()
            .split_whitespace()
            .last()
            .unwrap_or("")
            .to_string();
        cursor = found.end().max(cursor + 1);
        let Some(open) = source[found.end()..].find('{').map(|pos| found.end() + pos) else {
            continue;
        };
        let Some(close) = find_matching(source, open, b'{', b'}') else {
            continue;
        };
        let header = &source[found.end()..open];
        let mut super_types = Vec::new();
        if let Some(extends_at) = header.find("extends") {
            for part in header[extends_at + "extends".len()..].split(',') {
                let (base, _) = split_generics(part);
                if !base.trim().is_empty() {
                    super_types.push(base.trim().to_string());
                }
            }
        }
        batch.push(SemanticFact::new(
            format!("type:{file}:{name}"),
            FactKind::Type,
            file,
            index.span(found.start(), close + 1),
            Confidence::Extracted,
            FactPayload::Type(TypeFact {
                name: name.clone(),
                qualified_name: None,
                type_kind: "interface".to_string(),
                super_types,
                generic_args: Vec::new(),
                annotations: Vec::new(),
                table_name: None,
            }),
        ));
        for field in FIELD_LINE.captures_iter(&source[open + 1..close]) {
            let Some(field_name) = field.get(1).map(|m| m.as_str()) else {
                continue;
            };
            let optional = field.get(2).is_some();
            let raw_type = field.get(3).map(|m| m.as_str()).unwrap_or("").trim();
            let (type_name, generic_args) = split_generics(raw_type);
            batch.push(SemanticFact::new(
                format!("field:{file}:{name}.{field_name}"),
                FactKind::Field,
                file,
                index.span(
                    open + 1 + field.get(0).map(|m| m.start()).unwrap_or(0),
                    open + 1 + field.get(0).map(|m| m.end()).unwrap_or(0),
                ),
                Confidence::Extracted,
                FactPayload::Field(FieldFact {
                    owner: name.clone(),
                    name: field_name.to_string(),
                    type_name,
                    generic_args,
                    required: !optional,
                    persistent: false,
                    serialized_name: None,
                }),
            ));
        }
        cursor = close.saturating_add(1);
    }
}

fn extract_type_aliases(source: &str, file: &str, index: &LineIndex, batch: &mut FactBatch) {
    for found in TYPE_ALIAS.captures_iter(source) {
        let Some(name_match) = found.get(1) else {
            continue;
        };
        let Some(whole) = found.get(0) else {
            continue;
        };
        let name = name_match.as_str();
        let rest = &source[whole.end()..];
        let end = rest
            .find(|ch: char| ch == ';' || ch == '\n')
            .map(|pos| whole.end() + pos)
            .unwrap_or(source.len());
        let declaration = &source[whole.end()..end];
        let mut super_types = Vec::new();
        if let Some((base, args)) = declaration.split_once('<') {
            let base = base.trim();
            if matches!(base, "Omit" | "Pick" | "Partial" | "Required" | "Readonly") {
                if let Some(first) = args.split(',').next() {
                    super_types.push(first.trim().to_string());
                }
            }
        }
        if let Some(amp) = declaration.find('&') {
            super_types.push(declaration[..amp].trim().to_string());
            super_types.push(declaration[amp + 1..].trim().to_string());
        }
        batch.push(SemanticFact::new(
            format!("type:{file}:{name}"),
            FactKind::Type,
            file,
            index.span(whole.start(), end),
            Confidence::Inferred,
            FactPayload::Type(TypeFact {
                name: name.to_string(),
                qualified_name: None,
                type_kind: "alias".to_string(),
                super_types,
                generic_args: Vec::new(),
                annotations: Vec::new(),
                table_name: None,
            }),
        ));
    }
}

fn extract_http_calls(source: &str, file: &str, index: &LineIndex, batch: &mut FactBatch) {
    for found in GENERIC_REQUEST.captures_iter(source) {
        let Some(whole) = found.get(0) else {
            continue;
        };
        let response_type = found.get(1).map(|m| m.as_str().trim().to_string());
        let url = found
            .get(2)
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        if url.is_empty() {
            continue;
        }
        batch.push(SemanticFact::new(
            format!("http:{file}:generic:{url}"),
            FactKind::HttpCall,
            file,
            index.span(whole.start(), whole.end()),
            Confidence::Extracted,
            FactPayload::HttpCall(HttpCallFact {
                caller: format!("{file}#request"),
                url,
                // The wrapper does not state a verb; the resolver matches it
                // against every route shape instead of assuming GET.
                http_method: None,
                response_type,
                request_type: None,
            }),
        ));
    }
    for found in VERB_REQUEST.captures_iter(source) {
        let Some(whole) = found.get(0) else {
            continue;
        };
        let verb = found
            .get(1)
            .map(|m| m.as_str().to_ascii_uppercase())
            .unwrap_or_else(|| "GET".to_string());
        let response_type = found.get(2).map(|m| m.as_str().trim().to_string());
        let url = found
            .get(3)
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        if url.is_empty() {
            continue;
        }
        batch.push(SemanticFact::new(
            format!("http:{file}:{verb}:{url}"),
            FactKind::HttpCall,
            file,
            index.span(whole.start(), whole.end()),
            Confidence::Extracted,
            FactPayload::HttpCall(HttpCallFact {
                caller: format!("{file}#{verb}"),
                url,
                http_method: Some(verb),
                response_type,
                request_type: None,
            }),
        ));
    }
}

fn extract_ui_fields(source: &str, file: &str, index: &LineIndex, batch: &mut FactBatch) {
    for found in V_MODEL.captures_iter(source) {
        emit_ui(&found, "v_model", file, index, batch);
    }
    for found in PROP.captures_iter(source) {
        emit_ui(&found, "table_column", file, index, batch);
    }
    for found in SCOPE_ROW.captures_iter(source) {
        let Some(whole) = found.get(0) else {
            continue;
        };
        let Some(path) = found.get(1) else {
            continue;
        };
        batch.push(SemanticFact::new(
            format!("ui:{file}:scope.row.{}", path.as_str()),
            FactKind::UiField,
            file,
            index.span(whole.start(), whole.end()),
            Confidence::Extracted,
            FactPayload::UiField(UiFieldFact {
                owner: file.to_string(),
                path: path.as_str().to_string(),
                source_kind: "interpolation".to_string(),
            }),
        ));
    }
    for found in INTERPOLATION.captures_iter(source) {
        let Some(whole) = found.get(0) else {
            continue;
        };
        let Some(expression) = found.get(1) else {
            continue;
        };
        for path in expression
            .as_str()
            .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' || ch == '$'))
            .filter(|part| part.contains('.') && !part.starts_with('.'))
        {
            batch.push(SemanticFact::new(
                format!("ui:{file}:expr:{path}"),
                FactKind::UiField,
                file,
                index.span(whole.start(), whole.end()),
                Confidence::Heuristic,
                FactPayload::UiField(UiFieldFact {
                    owner: file.to_string(),
                    path: path.to_string(),
                    source_kind: "interpolation".to_string(),
                }),
            ));
        }
    }
}

fn emit_ui(
    found: &regex::Captures<'_>,
    source_kind: &str,
    file: &str,
    index: &LineIndex,
    batch: &mut FactBatch,
) {
    let Some(whole) = found.get(0) else {
        return;
    };
    let Some(path) = found.get(1) else {
        return;
    };
    let path = path.as_str().trim();
    if path.is_empty() {
        return;
    }
    batch.push(SemanticFact::new(
        format!("ui:{file}:{source_kind}:{path}"),
        FactKind::UiField,
        file,
        index.span(whole.start(), whole.end()),
        Confidence::Inferred,
        FactPayload::UiField(UiFieldFact {
            owner: file.to_string(),
            path: path.to_string(),
            source_kind: source_kind.to_string(),
        }),
    ));
}
