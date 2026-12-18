//! Call-relation extraction for a single tree-sitter call match.
//!
//! Converts one `QueryMatch` from the call query into a `Relation` with an
//! unresolved callee name. The caller is located via `EntityIndex`; matches
//! outside any entity become file-level relations so module-level calls
//! survive into the relation graph.

use super::entity_index::EntityIndex;
use super::relation_handlers::{
    build_full_callee_name, determine_call_relation_type, extract_receiver_name,
    find_callee_capture, normalize_callee_name,
};
use crate::parser::extractor::utils;
use crate::parser::stdlib::StdlibDetector;
use crate::tree_sitter_query::executor::QueryMatch;
use cce_types::language::Language;
use cce_types::{Relation, RelationTarget, RelationType, StdlibCategory};
use tree_sitter::Tree;

/// Process a call match and extract a relation.
///
/// Calls without a containing entity (module-level statements, top-level
/// script code) are emitted as file-level relations instead of being
/// dropped, so module-level calls survive into the relation graph.
pub(crate) fn process_call_match(
    mat: &QueryMatch,
    index: &EntityIndex,
    language: &Language,
    file_id: Option<i64>,
    tree: &Tree,
    source: &str,
    heuristics_registry: Option<&cce_plugin::PluginRegistry>,
) -> Option<Relation> {
    // Find the callee name
    let callee_capture = find_callee_capture(mat, source)?;

    // Determine relation type first (needed for caller lookup strategy)
    let relation_type = determine_call_relation_type(&callee_capture.name);

    // Find caller using entity index with relation-type-aware lookup
    let call_start = mat.captures.first().map(|c| c.start_byte).unwrap_or(0);
    let caller_id = index.find_caller_by_type(call_start, relation_type);

    // Create span from capture
    let span = utils::create_span_from_capture(callee_capture);
    let callee_name = build_full_callee_name(mat, language, tree, source)
        .unwrap_or_else(|| normalize_callee_name(callee_capture.text_from_source(source)));

    // Pre-compute argument count using AST when available.
    // This avoids re-scanning source text later in local_call_resolver.
    let argument_count = count_call_arguments(&relation_type, callee_capture, tree);
    // Structured call-site facts: receiver expression and argument
    // texts come from the same captures the callee name is built from,
    // so downstream inference never needs to re-split source text.
    let receiver = extract_receiver_name(mat, language, tree, source);
    let argument_texts = extract_argument_texts(&relation_type, callee_capture, tree, source);
    // Grammars whose call node is not a `call_expression` (Java
    // method_invocation, Python call) yield no AST count above; the
    // extracted texts are authoritative for those shapes.
    let argument_count =
        argument_count.or_else(|| argument_texts.as_ref().map(|texts| texts.len()));

    // Detect stdlib and set its category. This is the PRIMARY detection point for
    // relations (the single source of truth for RawRelationData.stdlib_category).
    //
    // # Design: Why Detect Here?
    //
    // We detect stdlib at relation extraction time (not just during entity parsing)
    // because:
    // 1. Relations reference targets that may be external (different files/packages)
    // 2. We use is_stdlib_by_type() with RelationType for higher accuracy than
    //    simple name matching
    // 3. This ensures RawRelationData.stdlib_category is always populated
    //
    // Stdlib identity lives only here for relations: entities no longer carry
    // a built-in stdlib flag (`mark_plugin_declared_external` copies plugin
    // declarations only), so `stdlib_category` on the edge is the one place a
    // reference's stdlib-ness is recorded.
    //
    // See STDLIB_SUMMARY.md for design rationale and architecture.
    let stdlib_category =
        classify_stdlib_category(&callee_name, &relation_type, language, heuristics_registry);

    Some(match caller_id {
        Some(caller_id) => Relation::new(
            caller_id,
            RelationTarget::unresolved(callee_name),
            relation_type,
            span,
        )
        .with_stdlib_category(stdlib_category)
        .with_argument_count(argument_count)
        .with_receiver(receiver.clone())
        .with_argument_texts(argument_texts.clone()),
        // Module-level call: no containing entity. Keep the edge as a
        // file-level relation so it survives into the graph instead
        // of being silently dropped.
        None => Relation::file_relation(
            file_id.unwrap_or(0),
            RelationTarget::unresolved(callee_name),
            relation_type,
            span,
        )
        .with_stdlib_category(stdlib_category)
        .with_argument_count(argument_count)
        .with_receiver(receiver)
        .with_argument_texts(argument_texts),
    })
}

/// Remove duplicate call edges for the same call site.
///
/// Overlapping query patterns emit several edges for one call site: Go's
/// generic `call.callback` matches any `f(x)` alongside the precise
/// `call.direct`, and JS/TS `call.hof` captures the callee as a whole
/// member expression (`app.use`) while `call.method` captures only the
/// property identifier (`use`). The duplicates may carry different raw
/// names for the same site (`group.combineHandlers` from the method path
/// versus bare `combineHandlers` from the callback path), so grouping is by
/// caller plus the normalized trailing name segment; only spans that
/// overlap merge into one site. Keep one edge per site, preferring the
/// higher-priority relation type and, on a tie, the shorter (more precise)
/// span, so the call graph has no duplicate rows and downstream span
/// matching stays consistent.
/// Receiver, argument texts, and argument count harvested from a
/// dropped duplicate call relation for rehoming onto the cluster keeper.
type CallSiteFacts = (Option<String>, Option<Vec<String>>, Option<usize>);

pub(crate) fn deduplicate_call_relations(relations: &mut Vec<Relation>) {
    use std::collections::{HashMap, HashSet};
    if relations.len() <= 1 {
        return;
    }
    fn priority(ty: &RelationType) -> u8 {
        match ty {
            RelationType::CallbackCall => 1,
            RelationType::DirectCall
            | RelationType::InstanceMethodCall
            | RelationType::StaticMethodCall
            | RelationType::ChainedMethodCall
            | RelationType::ConstructorCall
            | RelationType::GenericCall
            | RelationType::MacroCall
            | RelationType::GoroutineCall
            | RelationType::DeferredCall
            | RelationType::AsyncCall
            | RelationType::HigherOrderCall
            | RelationType::PointerCall => 3,
            _ => 2,
        }
    }
    fn span_len(rel: &Relation) -> usize {
        rel.span.end_byte.saturating_sub(rel.span.start_byte)
    }
    fn trailing_segment(name: &str) -> &str {
        let end = name.rfind(['.', ':']).map(|pos| pos + 1).unwrap_or(0);
        &name[end.min(name.len())..]
    }

    // Group call-relation indices by (caller, trailing name segment).
    // Raw names differ per capture path for one site, so the trailing
    // segment after the last receiver separator is the grouping key;
    // distinct call sites still separate out via the span-overlap sweep.
    let mut groups: HashMap<(i64, &str), Vec<usize>> = HashMap::new();
    for (idx, rel) in relations.iter().enumerate() {
        if rel.relation_type.is_call() {
            groups
                .entry((rel.caller_id, trailing_segment(rel.dst_name())))
                .or_default()
                .push(idx);
        }
    }

    let mut drop: HashSet<usize> = HashSet::new();
    // Call-site facts rehomed onto the kept relation of each cluster:
    // keeper index -> (receiver, argument_texts, argument_count) taken
    // from dropped duplicates that carry them, so the surviving edge
    // keeps the richest facts any capture of the site produced.
    let mut inherit: HashMap<usize, CallSiteFacts> = HashMap::new();
    for idxs in groups.values() {
        if idxs.len() <= 1 {
            continue;
        }
        let mut sorted = idxs.clone();
        sorted.sort_by_key(|&i| (relations[i].span.start_byte, relations[i].span.end_byte));
        // Sweep the group in start order; consecutive spans that overlap
        // form one call site.
        let mut cluster: Vec<usize> = vec![sorted[0]];
        let mut cluster_end = relations[sorted[0]].span.end_byte;
        let mut finish = |cluster: &mut Vec<usize>, drop: &mut HashSet<usize>| {
            let mut best = cluster[0];
            for &i in &cluster[1..] {
                let (pa, pb) = (
                    priority(&relations[best].relation_type),
                    priority(&relations[i].relation_type),
                );
                if pb > pa || (pb == pa && span_len(&relations[i]) < span_len(&relations[best])) {
                    best = i;
                }
            }
            drop.extend(cluster.iter().copied().filter(|&i| i != best));
            if cluster.len() > 1 {
                let receiver = cluster.iter().find_map(|&i| relations[i].receiver.clone());
                let texts = cluster
                    .iter()
                    .find_map(|&i| relations[i].argument_texts.clone());
                let count = cluster.iter().find_map(|&i| relations[i].argument_count);
                if receiver.is_some() || texts.is_some() || count.is_some() {
                    inherit.insert(best, (receiver, texts, count));
                }
            }
            cluster.clear();
        };
        for &i in &sorted[1..] {
            if relations[i].span.start_byte > cluster_end {
                finish(&mut cluster, &mut drop);
            }
            cluster.push(i);
            cluster_end = cluster_end.max(relations[i].span.end_byte);
        }
        finish(&mut cluster, &mut drop);
    }

    for (idx, (receiver, texts, count)) in &inherit {
        let rel = &mut relations[*idx];
        if rel.receiver.is_none() {
            rel.receiver = receiver.clone();
        }
        if rel.argument_texts.is_none() {
            rel.argument_texts = texts.clone();
        }
        if rel.argument_count.is_none() {
            rel.argument_count = *count;
        }
    }
    if drop.is_empty() {
        return;
    }
    let mut kept = Vec::with_capacity(relations.len());
    for (idx, rel) in relations.drain(..).enumerate() {
        if !drop.contains(&idx) {
            kept.push(rel);
        }
    }
    *relations = kept;
}

/// Extract calls nested inside Rust macro arguments (`println!("{}", run())`).
///
/// tree-sitter-rust leaves macro bodies as opaque `token_tree` nodes, so a
/// call in a formatting-macro argument is invisible to the call query and
/// the `main → run` edge is lost. This pass re-scans each macro's token
/// tree for `ident(` shapes and emits a `DirectCall` edge for each one that
/// names a known same-file function. Gating on the file's function names
/// keeps the textual scan precise: unknown identifiers (macros, keywords,
/// external calls) produce no edge.
pub(crate) fn extract_macro_inner_calls(
    matches: &[QueryMatch],
    index: &EntityIndex,
    language: &Language,
    file_id: Option<i64>,
    tree: &Tree,
    source: &str,
    function_names: &std::collections::HashSet<String>,
) -> Vec<Relation> {
    if *language != Language::Rust || function_names.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for mat in matches {
        let Some(callee_capture) = mat.captures.iter().find(|c| {
            c.name.contains(".macro") && (c.name.ends_with(".name") || c.name.ends_with(".macro"))
        }) else {
            continue;
        };
        let Some(token_tree) = find_macro_token_tree(tree, callee_capture.start_byte) else {
            continue;
        };
        let macro_name = normalize_callee_name(callee_capture.text_from_source(source));
        let call_start = mat.captures.first().map(|c| c.start_byte).unwrap_or(0);
        let caller = index.find_caller_by_type(call_start, RelationType::DirectCall);
        let tree_text = source
            .get(token_tree.start_byte()..token_tree.end_byte())
            .unwrap_or_default();
        for (name, offset) in scan_call_idents(tree_text) {
            if name == macro_name || !function_names.contains(&name) {
                continue;
            }
            let abs = token_tree.start_byte() + offset;
            let span = cce_types::Span::from_byte_range(source, abs, abs + name.len());
            let Some(span) = span else { continue };
            let target = RelationTarget::unresolved(name.clone());
            let rel = match caller {
                Some(caller_id) => Relation::new(caller_id, target, RelationType::DirectCall, span),
                None => Relation::file_relation(
                    file_id.unwrap_or(0),
                    target,
                    RelationType::DirectCall,
                    span,
                ),
            };
            out.push(rel);
        }
    }
    out
}

/// Locate the `token_tree` of the macro invocation enclosing `byte_offset`.
fn find_macro_token_tree(tree: &Tree, byte_offset: usize) -> Option<tree_sitter::Node<'_>> {
    let mut node = tree
        .root_node()
        .descendant_for_byte_range(byte_offset, byte_offset)?;
    loop {
        if node.kind() == "macro_invocation" {
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                if child.kind() == "token_tree" {
                    return Some(child);
                }
            }
            return None;
        }
        node = node.parent()?;
    }
}

/// Scan text for `ident(` call shapes, skipping keywords, string literals,
/// comments and macro invocations (`ident!`).
fn scan_call_idents(text: &str) -> Vec<(String, usize)> {
    const KEYWORDS: &[&str] = &[
        "as", "async", "await", "break", "const", "continue", "crate", "do", "dyn", "else", "enum",
        "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "macro", "match", "mod",
        "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super",
        "trait", "true", "try", "type", "typeof", "unsafe", "use", "where", "while", "yield",
    ];
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        if !text.is_char_boundary(i) {
            i = cce_utils::text::ceil_char_boundary(text, i);
            continue;
        }
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' => {
                // Rust raw strings (`r"..."`, `r#"..."#`) start with `r`;
                // the quote still terminates the literal for scan purposes.
                quote = Some(b'"');
                i += 1;
            }
            b'\'' => {
                // Lifetimes (`'a`) vs char literals (`'x'`): only treat as a
                // literal when a closing quote follows within 3 bytes.
                let is_char = bytes.get(i + 2).is_some_and(|c| *c == b'\'')
                    || bytes.get(i + 3).is_some_and(|c| *c == b'\'');
                if is_char {
                    quote = Some(b'\'');
                }
                i += 1;
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
            }
            b'A'..=b'Z' | b'a'..=b'z' | b'_' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                let name = &text[start..i];
                let mut j = i;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                // `ident!` is a nested macro, not a call; `ident::`/`ident.`
                // are paths handled by the qualified-call patterns.
                if bytes.get(j) == Some(&b'(') && !KEYWORDS.contains(&name) {
                    out.push((name.to_string(), start));
                }
            }
            _ => {
                i += 1;
            }
        }
    }
    out
}

/// Count call arguments from the AST for call-type relations.
///
/// Finds the `call_expression` ancestor of the callee capture and counts its
/// arguments. Returns `None` for non-call relation types or when the AST
/// node cannot be located.
/// Extract argument source texts from the call node's `arguments` field.
///
/// Walks from the callee capture to the enclosing call node (same
/// ancestor search as the argument count) and returns each named
/// argument child's text. Node kinds cover the call shapes whose
/// grammars expose an `arguments` field; shapes without one (macro
/// invocations, special forms) return `None` and downstream falls
/// back to source text.
fn extract_argument_texts(
    relation_type: &RelationType,
    callee_capture: &crate::tree_sitter_query::executor::Capture,
    tree: &Tree,
    source: &str,
) -> Option<Vec<String>> {
    if !relation_type.is_call() {
        return None;
    }
    let callee_node = tree
        .root_node()
        .descendant_for_byte_range(callee_capture.start_byte, callee_capture.end_byte)?;
    let mut current = Some(callee_node);
    while let Some(node) = current {
        if matches!(
            node.kind(),
            "call_expression"
                | "call"
                | "method_invocation"
                | "function_call"
                | "invocation_expression"
                | "object_creation_expression"
        ) {
            let args_node = node.child_by_field_name("arguments")?;
            let mut cursor = args_node.walk();
            let texts: Vec<String> = args_node
                .children(&mut cursor)
                .filter(|child| child.is_named())
                .filter_map(|child| child.utf8_text(source.as_bytes()).ok())
                .map(str::to_string)
                .collect();
            return Some(texts);
        }
        current = node.parent();
    }
    None
}

fn count_call_arguments(
    relation_type: &RelationType,
    callee_capture: &crate::tree_sitter_query::executor::Capture,
    tree: &Tree,
) -> Option<usize> {
    if !relation_type.is_call() {
        return None;
    }
    // Find the call expression node using the callee capture's byte range.
    // The callee capture is typically a child of the call expression,
    // so we walk up to find the call_expression ancestor.
    let callee_node = tree
        .root_node()
        .descendant_for_byte_range(callee_capture.start_byte, callee_capture.end_byte);
    callee_node.and_then(|node| {
        // Walk up to find the call_expression ancestor
        let mut current = Some(node);
        while let Some(n) = current {
            if n.kind() == "call_expression"
                || n.kind() == "macro_invocation"
                || n.kind() == "function_call"
            {
                return cce_parser_core::count_call_arguments_from_node(n);
            }
            current = n.parent();
        }
        None
    })
}

/// Classify the stdlib category of a callee using its qualified name.
///
/// Detection uses the qualified callee name (e.g. `console.log` derives its
/// category from the `console` prefix) together with the relation type for
/// higher accuracy than plain name matching.
fn classify_stdlib_category(
    callee_name: &str,
    relation_type: &RelationType,
    language: &Language,
    heuristics_registry: Option<&cce_plugin::PluginRegistry>,
) -> Option<StdlibCategory> {
    if !StdlibDetector::is_stdlib_by_type(callee_name, relation_type, language) {
        // Built-in tables miss everything outside their language set, which
        // is exactly the custom-language case: consult call-level plugin
        // heuristics before settling on the conservative answer. Built-in
        // languages never reach the plugins, so their behavior is unchanged.
        if !matches!(language, Language::Custom(_)) {
            return None;
        }
        let registry = heuristics_registry?;
        return crate::plugin::heuristics::classify_stdlib_call(
            registry,
            callee_name,
            Some(&relation_type.to_string()),
            None,
            Some(language.to_string().as_str()),
        );
    }
    // Remapped plugin languages inherit their host's categories.
    StdlibDetector::category(callee_name, language).or(Some(StdlibCategory::Other))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cce_plugin::{CodePlugin, PluginError, PluginMetadata, PluginRegistry};
    use std::collections::HashMap;
    use std::sync::Arc;

    /// Fake call-level heuristics plugin for category routing tests.
    struct FakeCallPlugin {
        meta: PluginMetadata,
        answer: Option<String>,
    }

    impl FakeCallPlugin {
        fn answering(id: &str, category: &str) -> Self {
            Self {
                meta: PluginMetadata {
                    id: id.to_string(),
                    name: id.to_string(),
                    version: "0.1.0".to_string(),
                    priority: 0,
                    capability_priorities: HashMap::new(),
                    capability_timeouts: HashMap::new(),
                    description: None,
                    capabilities: Vec::new(),
                },
                answer: Some(category.to_string()),
            }
        }
    }

    impl CodePlugin for FakeCallPlugin {
        fn metadata(&self) -> &PluginMetadata {
            &self.meta
        }
        fn supports_stdlib_call_heuristic(&self) -> bool {
            true
        }
        fn classify_stdlib_call(
            &self,
            _call_name: &str,
            _relation_type: Option<&str>,
        ) -> Result<Option<String>, PluginError> {
            Ok(self.answer.clone())
        }
    }

    fn registry_with_fake() -> PluginRegistry {
        let mut registry = PluginRegistry::new();
        registry.register(Arc::new(FakeCallPlugin::answering(
            "call-route-guard",
            "Collection",
        )));
        registry
    }

    /// Plugin contract: a native custom language consults call-level
    /// plugins when the built-in tables miss; without a registry the
    /// answer stays conservative.
    #[test]
    fn test_classify_custom_language_uses_plugin_on_builtin_miss() {
        let registry = registry_with_fake();
        let language = Language::Custom(7);
        assert_eq!(
            classify_stdlib_category(
                "tpl_emit",
                &RelationType::DirectCall,
                &language,
                Some(&registry),
            ),
            Some(StdlibCategory::Collection)
        );
        assert_eq!(
            classify_stdlib_category("tpl_emit", &RelationType::DirectCall, &language, None),
            None,
            "no registry keeps custom calls conservative"
        );
    }

    /// Built-in languages never reach plugins, even when one answers.
    #[test]
    fn test_classify_builtin_language_ignores_plugins() {
        let registry = registry_with_fake();
        assert_eq!(
            classify_stdlib_category(
                "my_widget",
                &RelationType::DirectCall,
                &Language::Rust,
                Some(&registry),
            ),
            None,
            "built-in miss stays a miss with plugins present"
        );
        assert_eq!(
            classify_stdlib_category(
                "Vec::new",
                &RelationType::DirectCall,
                &Language::Rust,
                Some(&registry),
            ),
            Some(StdlibCategory::Collection),
            "built-in hit keeps the built-in category"
        );
    }

    /// The bare duplicate wins on span length, but the qualified
    /// duplicate carries the structured call-site facts; the keeper
    /// must inherit them instead of losing the receiver entirely.
    #[test]
    fn dedup_keeper_inherits_facts_from_dropped_duplicate() {
        use cce_types::{EntityId, Span};
        let span = |start: usize, end: usize| Span {
            start_byte: start,
            end_byte: end,
            ..Span::default()
        };
        let bare = Relation::new(
            EntityId(1),
            RelationTarget::unresolved("get".to_string()),
            RelationType::DirectCall,
            span(10, 13),
        );
        let qualified = Relation::new(
            EntityId(1),
            RelationTarget::unresolved("config.get".to_string()),
            RelationType::DirectCall,
            span(4, 20),
        )
        .with_receiver(Some("config".to_string()))
        .with_argument_texts(Some(vec!["'env'".to_string()]));
        let mut relations = vec![qualified, bare];
        deduplicate_call_relations(&mut relations);
        assert_eq!(relations.len(), 1);
        assert_eq!(relations[0].receiver.as_deref(), Some("config"));
        assert_eq!(
            relations[0].argument_texts.as_deref(),
            Some(["'env'".to_string()].as_slice())
        );
    }
}
