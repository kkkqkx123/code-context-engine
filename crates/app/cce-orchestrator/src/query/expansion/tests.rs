use super::super::annotation::AnnotationMetadata;
use super::annotate::apply_annotated;
use super::scoring::neighbour_name;
use super::snippet::{is_call_like_line, window_excerpt};
use super::*;
use crate::query::annotation::AnnotatedResult;
use crate::query::relation_searcher::RelationSearcher;

fn hit(id: &str) -> super::super::types::SearchResult {
    super::super::types::SearchResult {
        id: id.to_string(),
        content: "fn a() {}".to_string(),
        start_line: 1,
        end_line: 1,
        ..Default::default()
    }
}

fn annotated(
    id: &str,
    expanded: bool,
    forward: usize,
    backward: usize,
    omitted: usize,
) -> AnnotatedResult {
    AnnotatedResult {
        id: id.to_string(),
        entity_id: None,
        name: String::new(),
        kind: String::new(),
        file_path: String::new(),
        score: 0.0,
        start_line: 1,
        end_line: 1,
        annotated_content: format!("annotated {id}"),
        involved_files: Vec::new(),
        metadata: AnnotationMetadata {
            expanded,
            expanded_nodes: forward + backward,
            forward_nodes: forward,
            backward_nodes: backward,
            omitted_self_evident: omitted,
            ..Default::default()
        },
        original_content: "fn a() {}".to_string(),
    }
}

#[test]
fn test_apply_annotated_maps_back_by_position() {
    let mut items = vec![hit("a"), hit("b"), hit("c")];
    let results = vec![
        annotated("a", true, 2, 1, 1),
        annotated("c", false, 0, 0, 0),
    ];
    apply_annotated(&mut items, &[0, 2], &results);
    assert_eq!(items[0].content, "annotated a");
    assert_eq!(
        items[0].metadata.get("expanded").map(String::as_str),
        Some("true")
    );
    assert_eq!(
        items[0].metadata.get("expanded_nodes").map(String::as_str),
        Some("3")
    );
    assert_eq!(
        items[0].metadata.get("forward_nodes").map(String::as_str),
        Some("2")
    );
    assert_eq!(
        items[0].metadata.get("backward_nodes").map(String::as_str),
        Some("1")
    );
    assert_eq!(
        items[0]
            .metadata
            .get("omitted_self_evident")
            .map(String::as_str),
        Some("1")
    );
    assert_eq!(items[1].content, "fn a() {}");
    assert!(items[1].metadata.is_empty());
    assert_eq!(items[2].content, "fn a() {}");
    assert!(items[2].metadata.is_empty());
}

#[test]
fn test_window_excerpt_keeps_head_and_tail() {
    // Long enough lines to cross the fast path (60 lines x ~40 chars).
    let body: String = (0..60)
        .map(|i| format!("line {i}: {}", "x".repeat(30)))
        .collect::<Vec<_>>()
        .join("\n");
    let excerpt = window_excerpt(
        &body,
        ExpansionShaping::default().max_unit_tokens,
        &ExpansionShaping::default().token_estimator,
    )
    .expect("oversized body must be windowed");
    assert!(excerpt.starts_with("line 0"));
    assert!(excerpt.contains("line 59"));
    assert!(excerpt.contains("excerpt: lines 25-56 of 60 omitted"));
    // Head and tail content is preserved around the omission marker.
    assert!(excerpt.contains("line 23"));
    assert!(excerpt.contains("line 57"));
}

#[test]
fn test_window_excerpt_keeps_call_context_lines() {
    // A long method whose dropped middle holds call sites: the calls
    // survive as context, each dropped run gets its own marker.
    let mut parts = Vec::new();
    for i in 0..60 {
        if i == 30 {
            parts.push("    do_work(arg);".to_string());
        } else if i == 40 {
            parts.push("    let value = compute(other);".to_string());
        } else {
            parts.push(format!("line {i}: {}", "x".repeat(30)));
        }
    }
    let body = parts.join("\n");
    let excerpt = window_excerpt(
        &body,
        ExpansionShaping::default().max_unit_tokens,
        &ExpansionShaping::default().token_estimator,
    )
    .expect("oversized body must be windowed");
    assert!(excerpt.contains("    do_work(arg);"));
    assert!(excerpt.contains("    let value = compute(other);"));
    assert!(excerpt.contains("excerpt: lines 25-30 of 60 omitted"));
    assert!(excerpt.contains("excerpt: lines 32-40 of 60 omitted"));
    assert!(excerpt.contains("excerpt: lines 42-56 of 60 omitted"));
    // Plain filler between the kept calls stays dropped.
    assert!(!excerpt.contains("line 35:"));
}

#[test]
fn test_window_excerpt_windows_dense_body_over_token_budget() {
    // Token budget alone decides; densely symbolic bodies are windowed
    // even when their character count is small.
    let body: String = (0..40)
        .map(|_| ";".repeat(38))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        window_excerpt(
            &body,
            ExpansionShaping::default().max_unit_tokens,
            &ExpansionShaping::default().token_estimator
        )
        .is_some()
    );
}

#[test]
fn test_path_filter_enforces_categories() {
    use cce_types::FileCategory;
    let filter = ExpansionPathFilter {
        include_categories: vec![FileCategory::Code],
        ..Default::default()
    };
    assert!(filter.allows("src/main.rs"));
    assert!(!filter.allows("README.md"));
    let excluded = ExpansionPathFilter {
        exclude_categories: vec![FileCategory::Config],
        ..Default::default()
    };
    assert!(!excluded.allows("Cargo.toml"));
    assert!(excluded.allows("src/main.rs"));
}

#[test]
fn test_shaping_defaults_match_legacy_budgets() {
    let shaping = ExpansionShaping::default();
    assert_eq!(shaping.max_seeds, 4);
    assert_eq!(shaping.context_lines, 1);
    assert_eq!(shaping.max_unit_tokens, 512);
}

#[test]
fn test_is_call_like_line() {
    assert!(is_call_like_line("    do_work(arg);"));
    assert!(is_call_like_line("    obj.method(arg);"));
    assert!(is_call_like_line("    foo ();"));
    assert!(!is_call_like_line("    let value = 42;"));
    assert!(!is_call_like_line("    // do_work(arg);"));
    assert!(!is_call_like_line("    #include <other>"));
    assert!(!is_call_like_line(""));
}

#[test]
fn test_window_excerpt_passes_short_body_through() {
    let budget = ExpansionShaping::default().max_unit_tokens;
    assert_eq!(
        window_excerpt(
            "fn a() {}",
            budget,
            &cce_utils::token_estimation::TokenEstimator::default()
        ),
        None
    );
    let short: String = (0..10)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(
        window_excerpt(
            &short,
            budget,
            &cce_utils::token_estimation::TokenEstimator::default()
        ),
        None
    );
}

fn scored_index_entity(id: u64, name: &str, start_row: usize, end_row: usize) -> cce_types::Entity {
    cce_types::Entity {
        id: cce_types::EntityId(id),
        kind: cce_types::EntityKind::Function,
        name: name.to_string(),
        signature: String::new(),
        parameters: Vec::new(),
        return_type: None,
        span: cce_types::Span::new(0, 0, start_row, 0, end_row, 0),
        depth: 0,
        parent: None,
        children: Vec::new(),
        doc_comment: None,
        modifiers: Vec::new(),
        attributes: std::collections::HashMap::new(),
        metadata: std::collections::HashMap::new(),
        is_stdlib: false,
        subtype: None,
        stdlib_category: None,
    }
}

fn scored_index_relation(
    caller: u64,
    callee: u64,
    relation_type: cce_types::RelationType,
    call_frequency: u64,
) -> cce_types::ResolvedRelation {
    cce_types::ResolvedRelation {
        caller: cce_types::EntityId(caller),
        callee_id: Some(cce_types::EntityId(callee)),
        callee_name: format!("callee{callee}"),
        relation_type,
        span: cce_types::Span::new(0, 0, 0, 0, 0, 0),
        is_external: false,
        external_type: None,
        callee_symbol: None,
        stdlib_category: None,
        owner_type: None,
        call_context: cce_types::relation::CallContext::Direct,
        overload_signature: None,
        call_frequency,
        cfg_condition: None,
    }
}

#[test]
fn test_resolve_scores_prefer_direct_and_frequent_edges() {
    use cce_codegraph::index::EntityIndexOps;
    use cce_types::RelationType;

    // One seed caller with three callees: a single direct call, a
    // repeated direct call, and a type reference. All share the seed,
    // so score order must follow edge confidence alone.
    let base = cce_codegraph::RelationIndex::new();
    base.add_function_with_path(
        cce_types::EntityId(1),
        scored_index_entity(1, "caller", 0, 9),
        "src/main.rs".to_string(),
    );
    for (id, name) in [
        (2u64, "direct_once"),
        (3, "direct_often"),
        (4, "type_target"),
    ] {
        base.add_function_with_path(
            cce_types::EntityId(id),
            scored_index_entity(id, name, 0, 2),
            "src/lib.rs".to_string(),
        );
    }
    for (callee, relation_type, frequency) in [
        (2u64, RelationType::DirectCall, 1),
        (3, RelationType::DirectCall, 4),
        (4, RelationType::TypeReference, 1),
    ] {
        base.add_resolved_relation(scored_index_relation(1, callee, relation_type, frequency));
    }
    let searcher = RelationSearcher::new(std::sync::Arc::new(
        cce_codegraph::CallChainQuery::from_index(base),
    ));

    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(dir.path().join("src")).expect("src dir");
    std::fs::write(
        dir.path().join("src/main.rs"),
        (0..10)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .expect("seed file");
    std::fs::write(
        dir.path().join("src/lib.rs"),
        "fn direct_once() {}\nfn direct_often() {}\nfn type_target() {}\n",
    )
    .expect("neighbour file");

    let request = ExpansionRequest {
        file_path: "src/main.rs".to_string(),
        start_line: 1,
        end_line: 5,
        forward_budget: 8,
        backward_budget: 0,
        include_callers: false,
        domains: vec!["call".to_string(), "reference".to_string()],
        path_filter: ExpansionPathFilter::default(),
        primary_score: 0.9,
        query_terms: Vec::new(),
        scoring: ExpansionScoring::default(),
        shaping: ExpansionShaping::default(),
    };
    let (forward, backward) = resolve_expansion_units_with_filter(&searcher, dir.path(), request);
    assert!(backward.is_empty());
    assert_eq!(forward.len(), 3);
    let score_of = |id: u64| {
        forward
            .iter()
            .find(|unit| unit.entity_id == Some(cce_types::EntityId(id)))
            .map(|unit| unit.score)
            .expect("neighbour unit present")
    };
    // Repeated direct calls outrank single-site ones, and direct calls
    // outrank type references.
    assert!(score_of(3) > score_of(2));
    assert!(score_of(2) > score_of(4));
    let relation_of = |id: u64| {
        forward
            .iter()
            .find(|unit| unit.entity_id == Some(cce_types::EntityId(id)))
            .and_then(|unit| unit.relation_type)
    };
    assert_eq!(relation_of(2), Some(RelationType::DirectCall));
    assert_eq!(relation_of(4), Some(RelationType::TypeReference));
}

fn scored_index_relation_at(
    caller: u64,
    callee: u64,
    relation_type: cce_types::RelationType,
    call_row_0: usize,
) -> cce_types::ResolvedRelation {
    let mut relation = scored_index_relation(caller, callee, relation_type, 1);
    relation.span = cce_types::Span::new(0, 0, call_row_0, 0, call_row_0, 8);
    relation
}

fn numbered_lines(prefix: &str, count: usize) -> String {
    (0..count)
        .map(|i| format!("{prefix} line {i}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn expansion_request(
    file: &str,
    start_line: u32,
    end_line: u32,
    forward: usize,
    backward: usize,
) -> ExpansionRequest {
    ExpansionRequest {
        file_path: file.to_string(),
        start_line,
        end_line,
        forward_budget: forward,
        backward_budget: backward,
        include_callers: backward > 0,
        domains: vec!["call".to_string()],
        path_filter: ExpansionPathFilter::default(),
        primary_score: 0.9,
        query_terms: Vec::new(),
        scoring: ExpansionScoring::default(),
        shaping: ExpansionShaping::default(),
    }
}

#[test]
fn test_forward_callsite_window_replaces_callee_body() {
    use cce_codegraph::index::EntityIndexOps;
    use cce_types::RelationType;

    // Caller spans 21 lines; the callee body is large on purpose to
    // prove the window comes from the caller file, not the callee.
    let base = cce_codegraph::RelationIndex::new();
    base.add_function_with_path(
        cce_types::EntityId(1),
        scored_index_entity(1, "caller", 0, 20),
        "src/main.rs".to_string(),
    );
    base.add_function_with_path(
        cce_types::EntityId(2),
        scored_index_entity(2, "big_callee", 0, 60),
        "src/lib.rs".to_string(),
    );
    base.add_resolved_relation(scored_index_relation_at(1, 2, RelationType::DirectCall, 10));
    let searcher = RelationSearcher::new(std::sync::Arc::new(
        cce_codegraph::CallChainQuery::from_index(base),
    ));

    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(dir.path().join("src")).expect("src dir");
    std::fs::write(dir.path().join("src/main.rs"), numbered_lines("caller", 21))
        .expect("caller file");
    std::fs::write(dir.path().join("src/lib.rs"), numbered_lines("callee", 61))
        .expect("callee file");

    let (forward, backward) = resolve_expansion_units_with_filter(
        &searcher,
        dir.path(),
        expansion_request("src/main.rs", 1, 21, 8, 0),
    );
    assert!(backward.is_empty());
    assert_eq!(forward.len(), 1);
    let unit = &forward[0];
    assert_eq!(unit.entity_id, Some(cce_types::EntityId(2)));
    assert_eq!(unit.name, "big_callee");
    assert_eq!(unit.file_path, "src/main.rs");
    assert_eq!((unit.start_line, unit.end_line), (10, 12));
    assert!(unit.code.contains("caller line 10"));
    assert!(!unit.code.contains("callee line"));
    assert!(unit.is_window);
    assert!(!unit.is_excerpt);
}

#[test]
fn test_backward_callsite_window_comes_from_caller_file() {
    use cce_codegraph::index::EntityIndexOps;
    use cce_types::RelationType;

    let base = cce_codegraph::RelationIndex::new();
    base.add_function_with_path(
        cce_types::EntityId(5),
        scored_index_entity(5, "caller", 0, 20),
        "src/main.rs".to_string(),
    );
    base.add_function_with_path(
        cce_types::EntityId(6),
        scored_index_entity(6, "callee", 0, 5),
        "src/lib.rs".to_string(),
    );
    base.add_resolved_relation(scored_index_relation_at(5, 6, RelationType::DirectCall, 15));
    let searcher = RelationSearcher::new(std::sync::Arc::new(
        cce_codegraph::CallChainQuery::from_index(base),
    ));

    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(dir.path().join("src")).expect("src dir");
    std::fs::write(dir.path().join("src/main.rs"), numbered_lines("caller", 21))
        .expect("caller file");
    std::fs::write(dir.path().join("src/lib.rs"), numbered_lines("callee", 6))
        .expect("callee file");

    let (forward, backward) = resolve_expansion_units_with_filter(
        &searcher,
        dir.path(),
        expansion_request("src/lib.rs", 1, 6, 0, 8),
    );
    assert!(forward.is_empty());
    assert_eq!(backward.len(), 1);
    let unit = &backward[0];
    assert_eq!(unit.entity_id, Some(cce_types::EntityId(5)));
    assert_eq!(unit.name, "caller");
    assert_eq!(unit.file_path, "src/main.rs");
    assert_eq!((unit.start_line, unit.end_line), (15, 17));
    assert!(unit.code.contains("caller line 15"));
    assert!(unit.is_window);
    assert!(!unit.is_excerpt);
}

#[test]
fn test_unavailable_span_falls_back_to_full_body() {
    use cce_codegraph::index::EntityIndexOps;
    use cce_types::RelationType;

    // A call edge without a source span has no anchor, so the
    // neighbour's full definition span is kept.
    let base = cce_codegraph::RelationIndex::new();
    base.add_function_with_path(
        cce_types::EntityId(1),
        scored_index_entity(1, "caller", 0, 9),
        "src/main.rs".to_string(),
    );
    base.add_function_with_path(
        cce_types::EntityId(2),
        scored_index_entity(2, "callee", 0, 2),
        "src/lib.rs".to_string(),
    );
    let mut relation = scored_index_relation(1, 2, RelationType::DirectCall, 1);
    relation.span = cce_types::Span::default();
    base.add_resolved_relation(relation);
    let searcher = RelationSearcher::new(std::sync::Arc::new(
        cce_codegraph::CallChainQuery::from_index(base),
    ));

    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(dir.path().join("src")).expect("src dir");
    std::fs::write(dir.path().join("src/main.rs"), numbered_lines("caller", 10))
        .expect("caller file");
    std::fs::write(dir.path().join("src/lib.rs"), numbered_lines("callee", 3))
        .expect("callee file");

    let (forward, _) = resolve_expansion_units_with_filter(
        &searcher,
        dir.path(),
        expansion_request("src/main.rs", 1, 10, 8, 0),
    );
    assert_eq!(forward.len(), 1);
    let unit = &forward[0];
    assert_eq!(unit.file_path, "src/lib.rs");
    assert_eq!((unit.start_line, unit.end_line), (1, 3));
    assert!(unit.code.contains("callee line 0"));
    assert!(!unit.is_excerpt);
}

#[test]
fn test_neighbour_name_fallbacks() {
    use cce_codegraph::index::EntityIndexOps;

    let base = cce_codegraph::RelationIndex::new();
    base.add_function_with_path(
        cce_types::EntityId(1),
        scored_index_entity(1, "known", 0, 2),
        "src/main.rs".to_string(),
    );
    let searcher = RelationSearcher::new(std::sync::Arc::new(
        cce_codegraph::CallChainQuery::from_index(base),
    ));
    assert_eq!(
        neighbour_name(&searcher, cce_types::EntityId(1), Some("fallback")),
        "known"
    );
    assert_eq!(
        neighbour_name(&searcher, cce_types::EntityId(9), Some("fallback")),
        "fallback"
    );
    assert_eq!(
        neighbour_name(&searcher, cce_types::EntityId(9), None),
        "entity:9"
    );
}

#[test]
fn test_forward_global_score_order_across_seeds() {
    use cce_codegraph::index::EntityIndexOps;
    use cce_types::RelationType;

    let base = cce_codegraph::RelationIndex::new();
    base.add_function_with_path(
        cce_types::EntityId(1),
        scored_index_entity(1, "seed_early", 0, 2),
        "src/main.rs".to_string(),
    );
    base.add_function_with_path(
        cce_types::EntityId(2),
        scored_index_entity(2, "seed_late", 0, 2),
        "src/main.rs".to_string(),
    );
    base.add_function_with_path(
        cce_types::EntityId(10),
        scored_index_entity(10, "weak_callee", 0, 2),
        "src/lib.rs".to_string(),
    );
    base.add_function_with_path(
        cce_types::EntityId(11),
        scored_index_entity(11, "strong_callee", 0, 2),
        "src/lib.rs".to_string(),
    );
    base.add_resolved_relation(scored_index_relation(1, 10, RelationType::DirectCall, 1));
    base.add_resolved_relation(scored_index_relation(2, 11, RelationType::DirectCall, 4));
    let searcher = RelationSearcher::new(std::sync::Arc::new(
        cce_codegraph::CallChainQuery::from_index(base),
    ));

    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(dir.path().join("src")).expect("src dir");
    std::fs::write(dir.path().join("src/main.rs"), numbered_lines("seed", 3)).expect("seed file");
    std::fs::write(
        dir.path().join("src/lib.rs"),
        "fn weak_callee() {}\nfn strong_callee() {}\nfn tail() {}\n",
    )
    .expect("neighbour file");

    let (forward, _) = resolve_expansion_units_with_filter(
        &searcher,
        dir.path(),
        expansion_request("src/main.rs", 1, 3, 1, 0),
    );
    assert_eq!(forward.len(), 1);
    assert_eq!(forward[0].entity_id, Some(cce_types::EntityId(11)));
}
