use super::super::types::ExpansionOrigin;
use super::*;

const PRIMARY_CODE: &str = "fn a() {\n    call_b();\n}";

fn input(content: &str, entity: u64) -> SearchResultInput {
    SearchResultInput {
        id: "r1".to_string(),
        entity_id: Some(EntityId(entity)),
        name: "primary".to_string(),
        kind: "function".to_string(),
        file_path: "src/main.rs".to_string(),
        start_line: 1,
        end_line: 3,
        content: content.to_string(),
        score: 0.9,
    }
}

fn unit(entity: u64, name: &str, origin: ExpansionOrigin) -> ExpandedUnit {
    unit_scored(entity, name, origin, 0.0)
}

fn input_scored(content: &str, entity: u64, score: f32) -> SearchResultInput {
    SearchResultInput {
        id: format!("r{entity}"),
        entity_id: Some(EntityId(entity)),
        name: "primary".to_string(),
        kind: "function".to_string(),
        file_path: "src/main.rs".to_string(),
        start_line: 1,
        end_line: 3,
        content: content.to_string(),
        score,
    }
}

fn unit_scored(entity: u64, name: &str, origin: ExpansionOrigin, score: f32) -> ExpandedUnit {
    ExpandedUnit::new(
        format!("fn {name}() {{\n    body\n}}"),
        format!("src/{name}.rs"),
        1,
        3,
        name.to_string(),
    )
    .with_entity_id(EntityId(entity))
    .with_score(score)
    .with_expansion(
        origin,
        if origin == ExpansionOrigin::Forward {
            "calls"
        } else {
            "called by"
        },
    )
}

fn expansion_config(cap: usize, callers: bool) -> RelationAnnotationConfig {
    RelationAnnotationConfig::new()
        .enable(true)
        .with_expansion(true)
        .with_expansion_budgets(cap, if callers { cap } else { 0 })
        .with_caller_expansion(callers)
        // These tests exercise the legacy expansion semantics; the
        // self-evident filter has dedicated tests below.
        .omit_self_evident_edges(false)
}

#[tokio::test]
async fn test_forward_and_backward_attached() {
    let annotator = RelationAnnotator::new(expansion_config(4, true));
    let result = annotator
        .annotate_single(
            input(PRIMARY_CODE, 1),
            vec![unit(2, "b", ExpansionOrigin::Forward)],
            vec![unit(3, "c", ExpansionOrigin::Backward)],
        )
        .await
        .expect("annotation ok");
    assert!(result.metadata.expanded);
    assert_eq!(result.metadata.forward_nodes, 1);
    assert_eq!(result.metadata.backward_nodes, 1);
    assert_eq!(result.metadata.expanded_nodes, 2);
    assert!(
        result
            .annotated_content
            .contains("<unit rel=\"calls\" location=\"src/b.rs:1-3\">")
    );
    assert!(
        result
            .annotated_content
            .contains("<unit rel=\"called by\" location=\"src/c.rs:1-3\">")
    );
}

#[tokio::test]
async fn test_budget_cap_per_direction() {
    let annotator = RelationAnnotator::new(expansion_config(2, true));
    let forward = (10..14)
        .map(|i| unit(i, &format!("f{i}"), ExpansionOrigin::Forward))
        .collect();
    let backward = vec![unit(20, "g", ExpansionOrigin::Backward)];
    let result = annotator
        .annotate_single(input(PRIMARY_CODE, 1), forward, backward)
        .await
        .expect("annotation ok");
    assert_eq!(result.metadata.forward_nodes, 2);
    assert_eq!(result.metadata.backward_nodes, 1);
}

#[tokio::test]
async fn test_duplicate_entity_dropped() {
    let annotator = RelationAnnotator::new(expansion_config(4, true));
    let forward = vec![
        unit(1, "dup", ExpansionOrigin::Forward),
        unit(2, "ok", ExpansionOrigin::Forward),
        unit(2, "again", ExpansionOrigin::Forward),
    ];
    let result = annotator
        .annotate_single(input(PRIMARY_CODE, 1), forward, Vec::new())
        .await
        .expect("annotation ok");
    assert_eq!(result.metadata.forward_nodes, 1);
}

#[tokio::test]
async fn test_callers_excluded_when_disabled() {
    let annotator = RelationAnnotator::new(expansion_config(4, false));
    let result = annotator
        .annotate_single(
            input(PRIMARY_CODE, 1),
            vec![unit(2, "b", ExpansionOrigin::Forward)],
            vec![unit(3, "c", ExpansionOrigin::Backward)],
        )
        .await
        .expect("annotation ok");
    assert_eq!(result.metadata.forward_nodes, 1);
    assert_eq!(result.metadata.backward_nodes, 0);
    assert!(!result.annotated_content.contains("called by"));
}

#[tokio::test]
async fn test_expansion_disabled_drops_units() {
    let annotator = RelationAnnotator::new(RelationAnnotationConfig::new().enable(true));
    let result = annotator
        .annotate_single(
            input(PRIMARY_CODE, 1),
            vec![unit(2, "b", ExpansionOrigin::Forward)],
            vec![unit(3, "c", ExpansionOrigin::Backward)],
        )
        .await
        .expect("annotation ok");
    assert!(!result.metadata.expanded);
    assert_eq!(result.metadata.expanded_nodes, 0);
}

#[tokio::test]
async fn test_annotation_disabled_shortcuts() {
    let annotator = RelationAnnotator::new(RelationAnnotationConfig::new());
    let result = annotator
        .annotate_single(
            input(PRIMARY_CODE, 1),
            vec![unit(2, "b", ExpansionOrigin::Forward)],
            Vec::new(),
        )
        .await
        .expect("annotation ok");
    assert!(!result.metadata.expanded);
    assert_eq!(result.annotated_content, PRIMARY_CODE);
}

#[tokio::test]
async fn test_stdlib_and_external_filtered() {
    let annotator = RelationAnnotator::new(expansion_config(4, true));
    let stdlib = unit(2, "b", ExpansionOrigin::Forward).with_stdlib(true);
    let external = unit(3, "c", ExpansionOrigin::Forward).with_external(true);
    let ok = unit(4, "d", ExpansionOrigin::Forward);
    let result = annotator
        .annotate_single(
            input(PRIMARY_CODE, 1),
            vec![stdlib, external, ok],
            Vec::new(),
        )
        .await
        .expect("annotation ok");
    assert_eq!(result.metadata.forward_nodes, 1);
    assert!(result.annotated_content.contains("fn d()"));
    assert!(!result.annotated_content.contains("fn b()"));
    assert!(!result.annotated_content.contains("fn c()"));
}

#[tokio::test]
async fn test_structural_edge_filtered_unless_allowed() {
    use cce_types::RelationType;

    let structural =
        || unit(2, "b", ExpansionOrigin::Forward).with_relation_type(RelationType::Inheritance);

    let annotator = RelationAnnotator::new(expansion_config(4, true));
    let result = annotator
        .annotate_single(input(PRIMARY_CODE, 1), vec![structural()], Vec::new())
        .await
        .expect("annotation ok");
    assert_eq!(result.metadata.forward_nodes, 0);

    let config = expansion_config(4, true).with_structural_edges(true);
    let annotator = RelationAnnotator::new(config);
    let result = annotator
        .annotate_single(input(PRIMARY_CODE, 1), vec![structural()], Vec::new())
        .await
        .expect("annotation ok");
    assert_eq!(result.metadata.forward_nodes, 1);
}

#[tokio::test]
async fn test_direction_internal_score_order() {
    let annotator = RelationAnnotator::new(expansion_config(1, true));
    // Low score arrives first; the high-score unit must win the single slot.
    let forward = vec![
        unit_scored(10, "low", ExpansionOrigin::Forward, 0.2),
        unit_scored(11, "high", ExpansionOrigin::Forward, 0.9),
    ];
    let result = annotator
        .annotate_single(input(PRIMARY_CODE, 1), forward, Vec::new())
        .await
        .expect("annotation ok");
    assert_eq!(result.metadata.forward_nodes, 1);
    assert!(result.annotated_content.contains("fn high()"));
    assert!(!result.annotated_content.contains("fn low()"));
}

#[tokio::test]
async fn test_truncated_uses_token_basis() {
    let config = RelationAnnotationConfig::new()
        .enable(true)
        .with_max_length(1000);
    let annotator = RelationAnnotator::new(config);
    // More than 1000 bytes but far fewer tokens: byte comparison would
    // report truncation, token comparison must not.
    let big = format!(
        "{}\n{}\n{}",
        "x".repeat(400),
        "y".repeat(400),
        "z".repeat(400)
    );
    let result = annotator
        .annotate_single(input(&big, 1), Vec::new(), Vec::new())
        .await
        .expect("annotation ok");
    assert!(result.annotated_content.len() > 1000);
    assert!(!result.metadata.truncated);
}

#[tokio::test]
async fn test_batch_keeps_all_results() {
    let config = RelationAnnotationConfig::new()
        .enable(true)
        .with_max_length(1000);
    let annotator = RelationAnnotator::new(config);
    let results = vec![
        (input(PRIMARY_CODE, 1), Vec::new(), Vec::new()),
        (input(PRIMARY_CODE, 2), Vec::new(), Vec::new()),
        (input(PRIMARY_CODE, 3), Vec::new(), Vec::new()),
    ];
    let annotated = annotator
        .annotate_batch(results)
        .await
        .expect("annotation ok");
    assert_eq!(annotated.len(), 3);
    for result in &annotated {
        assert!(result.annotated_content.contains("call_b"));
    }
}

#[tokio::test]
async fn test_self_evident_forward_dropped_when_primary_renders_fully() {
    // A direct call spelled in call shape in fully rendered primary code
    // is self-evident; backward callers are never affected.
    use cce_types::RelationType;

    let annotator = RelationAnnotator::new(expansion_config(4, true).omit_self_evident_edges(true));
    let direct =
        unit(2, "b", ExpansionOrigin::Forward).with_relation_type(RelationType::DirectCall);
    let result = annotator
        .annotate_single(
            input("fn a() {\n    b();\n}", 1),
            vec![direct],
            vec![unit(3, "c", ExpansionOrigin::Backward)],
        )
        .await
        .expect("annotation ok");
    assert_eq!(result.metadata.forward_nodes, 0);
    assert_eq!(result.metadata.backward_nodes, 1);
    assert_eq!(result.metadata.omitted_self_evident, 1);
    assert!(!result.annotated_content.contains("rel=\"calls\""));
    assert!(result.annotated_content.contains("rel=\"called by\""));
}

#[tokio::test]
async fn test_self_evident_keeps_direct_without_literal_evidence() {
    // The edge claims a call to `b` but the primary only shows a call to
    // `call_b`: the name never appears in call shape, so the edge stays.
    use cce_types::RelationType;

    let annotator = RelationAnnotator::new(expansion_config(4, true).omit_self_evident_edges(true));
    let direct =
        unit(2, "b", ExpansionOrigin::Forward).with_relation_type(RelationType::DirectCall);
    let result = annotator
        .annotate_single(input(PRIMARY_CODE, 1), vec![direct], Vec::new())
        .await
        .expect("annotation ok");
    assert_eq!(result.metadata.forward_nodes, 1);
    assert_eq!(result.metadata.omitted_self_evident, 0);
    assert!(result.annotated_content.contains("fn b()"));
}

#[tokio::test]
async fn test_self_evident_drops_static_call_with_evidence() {
    use cce_types::RelationType;

    let annotator = RelationAnnotator::new(expansion_config(4, true).omit_self_evident_edges(true));
    let static_call = unit(2, "Foo::bar", ExpansionOrigin::Forward)
        .with_relation_type(RelationType::StaticMethodCall);
    let result = annotator
        .annotate_single(
            input("fn a() {\n    Foo::bar();\n}", 1),
            vec![static_call],
            Vec::new(),
        )
        .await
        .expect("annotation ok");
    assert_eq!(result.metadata.forward_nodes, 0);
    assert_eq!(result.metadata.omitted_self_evident, 1);
}

#[tokio::test]
async fn test_self_evident_keeps_static_call_without_evidence() {
    use cce_types::RelationType;

    let annotator = RelationAnnotator::new(expansion_config(4, true).omit_self_evident_edges(true));
    let static_call = unit(2, "Foo::bar", ExpansionOrigin::Forward)
        .with_relation_type(RelationType::StaticMethodCall);
    let result = annotator
        .annotate_single(
            input("fn a() {\n    other();\n}", 1),
            vec![static_call],
            Vec::new(),
        )
        .await
        .expect("annotation ok");
    assert_eq!(result.metadata.forward_nodes, 1);
    assert_eq!(result.metadata.omitted_self_evident, 0);
}

#[tokio::test]
async fn test_self_evident_drops_constructor_with_evidence() {
    use cce_types::RelationType;

    let annotator = RelationAnnotator::new(expansion_config(4, true).omit_self_evident_edges(true));
    let ctor = unit(2, "Widget", ExpansionOrigin::Forward)
        .with_relation_type(RelationType::ConstructorCall);
    let result = annotator
        .annotate_single(
            input("fn a() {\n    let w = Widget();\n}", 1),
            vec![ctor],
            Vec::new(),
        )
        .await
        .expect("annotation ok");
    assert_eq!(result.metadata.forward_nodes, 0);
    assert_eq!(result.metadata.omitted_self_evident, 1);
}

#[tokio::test]
async fn test_self_evident_keeps_indirect_call() {
    use cce_types::RelationType;

    let annotator = RelationAnnotator::new(expansion_config(4, true).omit_self_evident_edges(true));
    let method =
        unit(2, "b", ExpansionOrigin::Forward).with_relation_type(RelationType::InstanceMethodCall);
    let result = annotator
        .annotate_single(input(PRIMARY_CODE, 1), vec![method], Vec::new())
        .await
        .expect("annotation ok");
    assert_eq!(result.metadata.forward_nodes, 1);
    assert_eq!(result.metadata.omitted_self_evident, 0);
    assert!(result.annotated_content.contains("fn b()"));
}

#[tokio::test]
async fn test_self_evident_keeps_unclassified_edge() {
    let annotator = RelationAnnotator::new(expansion_config(4, true).omit_self_evident_edges(true));
    let result = annotator
        .annotate_single(
            input(PRIMARY_CODE, 1),
            vec![unit(2, "b", ExpansionOrigin::Forward)],
            Vec::new(),
        )
        .await
        .expect("annotation ok");
    assert_eq!(result.metadata.forward_nodes, 1);
    assert_eq!(result.metadata.omitted_self_evident, 0);
}

#[tokio::test]
async fn test_self_evident_mixed_drops_only_evidenced() {
    use cce_types::RelationType;

    let annotator = RelationAnnotator::new(expansion_config(6, true).omit_self_evident_edges(true));
    let direct =
        unit(2, "call_b", ExpansionOrigin::Forward).with_relation_type(RelationType::DirectCall);
    let ghost =
        unit(3, "ghost", ExpansionOrigin::Forward).with_relation_type(RelationType::DirectCall);
    let static_call = unit(4, "Foo::make", ExpansionOrigin::Forward)
        .with_relation_type(RelationType::StaticMethodCall);
    let ctor = unit(5, "Widget", ExpansionOrigin::Forward)
        .with_relation_type(RelationType::ConstructorCall);
    let method =
        unit(6, "m", ExpansionOrigin::Forward).with_relation_type(RelationType::InstanceMethodCall);
    let unknown = unit(7, "u", ExpansionOrigin::Forward);
    let result = annotator
        .annotate_single(
            input(
                "fn a() {\n    call_b();\n    Foo::make();\n    let w = Widget();\n}",
                1,
            ),
            vec![direct, ghost, static_call, ctor, method, unknown],
            Vec::new(),
        )
        .await
        .expect("annotation ok");
    assert_eq!(result.metadata.forward_nodes, 3);
    assert_eq!(result.metadata.omitted_self_evident, 3);
    assert!(
        !result
            .annotated_content
            .contains("location=\"src/call_b.rs\"")
    );
    assert!(
        !result
            .annotated_content
            .contains("location=\"src/Foo::make.rs\"")
    );
    assert!(
        !result
            .annotated_content
            .contains("location=\"src/Widget.rs\"")
    );
    assert!(result.annotated_content.contains("fn ghost()"));
    assert!(result.annotated_content.contains("fn m()"));
    assert!(result.annotated_content.contains("fn u()"));
}

#[tokio::test]
async fn test_self_evident_releases_budget_before_cap() {
    use cce_types::RelationType;

    let annotator = RelationAnnotator::new(expansion_config(1, true).omit_self_evident_edges(true));
    let direct = unit_scored(2, "call_b", ExpansionOrigin::Forward, 0.9)
        .with_relation_type(RelationType::DirectCall);
    let method = unit_scored(3, "c", ExpansionOrigin::Forward, 0.1)
        .with_relation_type(RelationType::InstanceMethodCall);
    let result = annotator
        .annotate_single(input(PRIMARY_CODE, 1), vec![direct, method], Vec::new())
        .await
        .expect("annotation ok");
    assert_eq!(result.metadata.forward_nodes, 1);
    assert_eq!(result.metadata.omitted_self_evident, 1);
    assert!(result.annotated_content.contains("fn c()"));
    assert!(!result.annotated_content.contains("fn call_b()"));
}

#[tokio::test]
async fn test_self_evident_filter_kept_when_switch_off() {
    let config = expansion_config(4, true).omit_self_evident_edges(false);
    let annotator = RelationAnnotator::new(config);
    let result = annotator
        .annotate_single(
            input(PRIMARY_CODE, 1),
            vec![unit(2, "b", ExpansionOrigin::Forward)],
            Vec::new(),
        )
        .await
        .expect("annotation ok");
    assert_eq!(result.metadata.forward_nodes, 1);
}

#[tokio::test]
async fn test_self_evident_filter_kept_when_primary_omitted() {
    // omit_primary_body means the primary's call sites are not visible,
    // so forward expansion must survive.
    use cce_types::RelationType;

    let config = expansion_config(4, true)
        .omit_self_evident_edges(true)
        .omit_primary_body(true);
    let annotator = RelationAnnotator::new(config);
    let direct =
        unit(2, "b", ExpansionOrigin::Forward).with_relation_type(RelationType::DirectCall);
    let result = annotator
        .annotate_single(input(PRIMARY_CODE, 1), vec![direct], Vec::new())
        .await
        .expect("annotation ok");
    assert_eq!(result.metadata.forward_nodes, 1);
    assert_eq!(result.metadata.omitted_self_evident, 0);
}

#[tokio::test]
async fn test_self_evident_filter_kept_when_primary_downgraded() {
    // An oversized primary degrades to a reference: its code is not in
    // the output, so the callee relation is no longer self-evident.
    use cce_types::RelationType;

    let big = "x".repeat(5000);
    let config = expansion_config(4, true)
        .omit_self_evident_edges(true)
        .with_max_length(1000);
    let annotator = RelationAnnotator::new(config);
    let direct =
        unit(2, "b", ExpansionOrigin::Forward).with_relation_type(RelationType::DirectCall);
    let result = annotator
        .annotate_single(input(&big, 1), vec![direct], Vec::new())
        .await
        .expect("annotation ok");
    assert_eq!(result.metadata.forward_nodes, 1);
    assert_eq!(result.metadata.omitted_self_evident, 0);
}

#[tokio::test]
async fn test_batch_shared_dedup_drops_repeat_expansion() {
    // Hit 1 and hit 2 are different primaries, but both list entity 9 as
    // a callee. With the shared dedup (default on), only the first hit
    // keeps the expansion.
    let annotator = RelationAnnotator::new(expansion_config(4, true));
    let results = vec![
        (
            input(PRIMARY_CODE, 1),
            vec![unit(9, "shared", ExpansionOrigin::Forward)],
            Vec::new(),
        ),
        (
            input(PRIMARY_CODE, 2),
            vec![unit(9, "shared", ExpansionOrigin::Forward)],
            Vec::new(),
        ),
    ];
    let annotated = annotator
        .annotate_batch(results)
        .await
        .expect("annotation ok");
    assert_eq!(annotated[0].metadata.forward_nodes, 1);
    assert_eq!(annotated[1].metadata.forward_nodes, 0);
    assert!(!annotated[1].annotated_content.contains("fn shared()"));
}

#[tokio::test]
async fn test_batch_shared_dedup_off_keeps_independent_expansions() {
    let config = expansion_config(4, true).with_batch_shared_dedup(false);
    let annotator = RelationAnnotator::new(config);
    let results = vec![
        (
            input(PRIMARY_CODE, 1),
            vec![unit(9, "shared", ExpansionOrigin::Forward)],
            Vec::new(),
        ),
        (
            input(PRIMARY_CODE, 2),
            vec![unit(9, "shared", ExpansionOrigin::Forward)],
            Vec::new(),
        ),
    ];
    let annotated = annotator
        .annotate_batch(results)
        .await
        .expect("annotation ok");
    assert_eq!(annotated[0].metadata.forward_nodes, 1);
    assert_eq!(annotated[1].metadata.forward_nodes, 1);
}

#[tokio::test]
async fn test_shared_evident_name_kept_with_discount() {
    use cce_types::RelationType;

    // Both forwards share the name `dup`, so neither is dropped even
    // though both are evident; the discount demotes them below `other`.
    let annotator = RelationAnnotator::new(expansion_config(2, true).omit_self_evident_edges(true));
    let dup_high = unit_scored(2, "dup", ExpansionOrigin::Forward, 0.9)
        .with_relation_type(RelationType::DirectCall);
    let dup_low = unit_scored(3, "dup", ExpansionOrigin::Forward, 0.1)
        .with_relation_type(RelationType::DirectCall);
    let ghost = unit_scored(4, "ghost", ExpansionOrigin::Forward, 0.8)
        .with_relation_type(RelationType::DirectCall);
    let result = annotator
        .annotate_single(
            input("fn a() {\n    dup();\n}", 1),
            vec![dup_high, dup_low, ghost],
            Vec::new(),
        )
        .await
        .expect("annotation ok");
    assert_eq!(result.metadata.forward_nodes, 2);
    assert_eq!(result.metadata.omitted_self_evident, 0);
    assert!(result.annotated_content.contains("fn ghost()"));
    assert!(result.annotated_content.contains("fn dup()"));
}

#[tokio::test]
async fn test_batch_shared_dedup_higher_score_wins_regardless_of_order() {
    // The lower-scored hit arrives first, but the shared entity must be
    // won by the higher-scored hit. Output stays in input order so
    // callers can map results back positionally.
    let annotator = RelationAnnotator::new(expansion_config(4, true));
    let results = vec![
        (
            input_scored(PRIMARY_CODE, 1, 0.2),
            vec![unit(9, "shared", ExpansionOrigin::Forward)],
            Vec::new(),
        ),
        (
            input_scored(PRIMARY_CODE, 2, 0.9),
            vec![unit(9, "shared", ExpansionOrigin::Forward)],
            Vec::new(),
        ),
    ];
    let annotated = annotator
        .annotate_batch(results)
        .await
        .expect("annotation ok");
    assert_eq!(annotated[0].id, "r1");
    assert_eq!(annotated[1].id, "r2");
    assert_eq!(annotated[0].metadata.forward_nodes, 0);
    assert!(!annotated[0].annotated_content.contains("fn shared()"));
    assert_eq!(annotated[1].metadata.forward_nodes, 1);
    assert!(annotated[1].annotated_content.contains("fn shared()"));
}

#[tokio::test]
async fn test_batch_shared_dedup_primary_reserves_its_own_entity() {
    // An expansion unit whose entity equals another hit's primary entity
    // must be dropped by the shared dedup seeding.
    let annotator = RelationAnnotator::new(expansion_config(4, true));
    let results = vec![
        (input(PRIMARY_CODE, 1), Vec::new(), Vec::new()),
        (
            input(PRIMARY_CODE, 2),
            vec![unit(1, "hit1_primary", ExpansionOrigin::Backward)],
            Vec::new(),
        ),
    ];
    let annotated = annotator
        .annotate_batch(results)
        .await
        .expect("annotation ok");
    assert_eq!(annotated[1].metadata.backward_nodes, 0);
}
