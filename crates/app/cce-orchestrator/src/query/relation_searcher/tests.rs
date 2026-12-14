use super::*;
use cce_types::{EntityId, RelationType, ResolvedRelation};

#[test]
fn test_relation_query_options_default() {
    let options = RelationQueryOptions::default();
    assert_eq!(options.max_depth, 3);
    assert_eq!(options.offset, 0);
    assert_eq!(options.limit, 20);
    assert!(!options.include_start);
}

#[test]
fn test_relation_query_options_builder() {
    let options = RelationQueryOptions::new()
        .with_max_depth(5)
        .with_offset(10)
        .with_limit(50)
        .with_include_start(true);

    assert_eq!(options.max_depth, 5);
    assert_eq!(options.offset, 10);
    assert_eq!(options.limit, 50);
    assert!(options.include_start);
}

#[test]
fn test_path_query_options_default() {
    let options = PathQueryOptions::default();
    assert_eq!(options.max_depth, 10);
    assert_eq!(options.max_nodes, 10000);
}

#[test]
fn test_path_query_options_builder() {
    let options = PathQueryOptions::new()
        .with_max_depth(20)
        .with_max_nodes(5000);

    assert_eq!(options.max_depth, 20);
    assert_eq!(options.max_nodes, 5000);
}

fn entity(id: u64) -> cce_types::Entity {
    use cce_types::{Entity, EntityKind, Span};
    Entity {
        id: EntityId(id),
        kind: EntityKind::Function,
        name: format!("fn{id}"),
        signature: String::new(),
        parameters: Vec::new(),
        return_type: None,
        span: Span::default(),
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

/// Searcher whose entity 1 is called by entity 2 and implemented by
/// entity 3, i.e. two incoming edges from different relation domains.
fn mixed_domain_caller_searcher() -> RelationSearcher {
    use cce_codegraph::index::EntityIndexOps;
    use cce_types::relation::CallContext;

    let base = cce_codegraph::RelationIndex::new();
    for id in [1u64, 2, 3] {
        base.add_function_with_path(EntityId(id), entity(id), "src/lib.rs".to_string());
    }
    for (caller, relation_type) in [
        (2u64, RelationType::DirectCall),
        (3, RelationType::ImplAssociation),
    ] {
        base.add_resolved_relation(ResolvedRelation {
            caller: EntityId(caller),
            callee_id: Some(EntityId(1)),
            callee_name: "fn1".to_string(),
            relation_type,
            span: cce_types::Span::default(),
            is_external: false,
            external_type: None,
            callee_symbol: None,
            stdlib_category: None,
            owner_type: None,
            call_context: CallContext::Direct,
            overload_signature: None,
            call_frequency: 1,
            cfg_condition: None,
        });
    }
    RelationSearcher::new(Arc::new(CallChainQuery::from_index(base)))
}

#[test]
fn callers_carry_the_edge_that_reached_them() {
    let searcher = mixed_domain_caller_searcher();

    let callers = searcher.get_callers_paginated(EntityId(1), &RelationQueryOptions::default());

    assert_eq!(callers.len(), 2, "every relation domain is kept unfiltered");
    assert_eq!(callers[0].caller, EntityId(2));
    assert_eq!(callers[0].relation_type, RelationType::DirectCall);
    assert_eq!(callers[1].caller, EntityId(3));
    assert_eq!(
        callers[1].relation_type,
        RelationType::ImplAssociation,
        "the structural edge must be reported with its own type"
    );
}

#[test]
fn call_domain_filter_keeps_only_call_edges() {
    let searcher = mixed_domain_caller_searcher();
    let options = RelationQueryOptions::new()
        .with_relation_domains(vec!["call".to_string()])
        .with_include_external(false);

    let callers = searcher.get_callers_paginated(EntityId(1), &options);

    assert_eq!(callers.len(), 1);
    assert_eq!(callers[0].caller, EntityId(2));
    assert_eq!(callers[0].relation_type, RelationType::DirectCall);
}

#[test]
fn caller_pagination_applies_after_filtering() {
    let searcher = mixed_domain_caller_searcher();
    let options = RelationQueryOptions::new()
        .with_relation_domains(vec!["call".to_string()])
        .with_limit(1);

    let callers = searcher.get_callers_paginated(EntityId(1), &options);

    assert_eq!(callers.len(), 1, "limit counts call-domain callers only");
    assert_eq!(callers[0].caller, EntityId(2));
}

#[test]
fn missing_edge_is_dropped_instead_of_fabricated() {
    let searcher = mixed_domain_caller_searcher();

    let callers = searcher.get_callers_paginated(EntityId(2), &RelationQueryOptions::default());

    assert!(
        callers.is_empty(),
        "entity 2 has no incoming edge, so no caller may be reported"
    );
}
