use super::*;
use crate::index::vector_store::{MetadataStore, in_memory_metadata_store};
use cce_storage_common::MetadataStorage;
use cce_types::EntityId;

fn chunk_record(entity_ids: &[i64]) -> ChunkRecord {
    ChunkRecord::new(
        "chunk_x".to_string(),
        "src/main.rs".to_string(),
        "code".to_string(),
        1,
        2,
    )
    .with_entity_ids(entity_ids)
}

/// Seed chunks in two generations:
/// - `chunk_own` exists only in the own epoch (5)
/// - `chunk_parent` exists only in the parent epoch (4)
/// - `chunk_excluded` exists only in the parent epoch but belongs to an
///   overridden file, so it must never surface
async fn seed_two_generations() -> MetadataStore {
    let store = in_memory_metadata_store().expect("in-memory store");
    store
        .ensure_project(1, "/tmp/test")
        .await
        .expect("project should be ensured");
    let chunk = |id: &str, path: &str, epoch: i64| {
        ChunkRecord::new(id.to_string(), path.to_string(), "code".to_string(), 1, 2)
            .with_epoch(epoch)
            .with_project_id(1)
    };
    store
        .chunks_upsert(&[
            chunk("chunk_own", "src/new.rs", 5),
            chunk("chunk_parent", "src/old.rs", 4),
            chunk("chunk_excluded", "gone.rs", 4),
        ])
        .await
        .expect("chunks should be inserted");
    store
}

#[tokio::test]
async fn get_chunk_records_resolves_parent_misses_and_drops_overridden_files() {
    let store = seed_two_generations().await;
    let view = QueryFilter::inherited(5, Some(4), vec!["gone.rs".to_string()]).expect("valid view");

    let records = get_chunk_records_from_store(
        &store,
        &[
            "chunk_own".to_string(),
            "chunk_parent".to_string(),
            "chunk_excluded".to_string(),
        ],
        1,
        &view,
    )
    .await
    .expect("lookup should succeed")
    .expect("record map should be present");

    assert!(records.contains_key("chunk_own"));
    assert!(
        records.contains_key("chunk_parent"),
        "own-generation miss must resolve against the parent"
    );
    assert!(
        !records.contains_key("chunk_excluded"),
        "parent rows of overridden files must stay hidden"
    );
}

#[tokio::test]
async fn get_chunk_records_full_generation_ignores_other_epochs() {
    let store = seed_two_generations().await;
    let view = QueryFilter::new(5).expect("full view");

    let records = get_chunk_records_from_store(&store, &["chunk_parent".to_string()], 1, &view)
        .await
        .expect("lookup should succeed")
        .expect("record map should be present");
    assert!(
        !records.contains_key("chunk_parent"),
        "a full generation must not see foreign epochs"
    );
}

#[test]
fn test_enrich_populates_entity_ids_when_payload_empty() {
    let result = SearchResult {
        id: "chunk_x".to_string(),
        entity_ids: Vec::new(),
        ..Default::default()
    };
    let records = HashMap::from([("chunk_x".to_string(), chunk_record(&[7, 8]))]);
    let mut results = vec![result];
    enrich_results(
        &mut results,
        &records,
        None,
        2000,
        &cce_utils::token_estimation::TokenEstimator::default(),
    );

    assert_eq!(results[0].entity_ids, vec![EntityId(7), EntityId(8)]);
}

#[test]
fn test_enrich_keeps_payload_when_populated() {
    let result = SearchResult {
        id: "chunk_x".to_string(),
        entity_ids: vec![EntityId(7), EntityId(8)],
        ..Default::default()
    };
    let records = HashMap::from([("chunk_x".to_string(), chunk_record(&[7, 8]))]);
    let mut results = vec![result];
    enrich_results(
        &mut results,
        &records,
        None,
        2000,
        &cce_utils::token_estimation::TokenEstimator::default(),
    );

    assert_eq!(results[0].entity_ids, vec![EntityId(7), EntityId(8)]);
}

#[test]
fn test_enrich_names_single_entity_hit_by_its_own_name() {
    let mut record = chunk_record(&[7, 8]);
    record.entity_names =
        serde_json::to_string(&["alpha".to_string(), "beta".to_string()]).expect("serialize names");
    let records = HashMap::from([("chunk_x".to_string(), record)]);

    // Expanded hit for entity 8 must carry "beta", not the group title.
    let result = SearchResult {
        id: "chunk_x".to_string(),
        entity_ids: vec![EntityId(8)],
        name: "stale".to_string(),
        ..Default::default()
    };
    let mut results = vec![result];
    enrich_results(
        &mut results,
        &records,
        None,
        2000,
        &cce_utils::token_estimation::TokenEstimator::default(),
    );
    assert_eq!(results[0].name, "beta");
}

#[test]
fn test_choose_entity_name_falls_back_to_first_named_entry() {
    assert_eq!(
        choose_entity_name("[1,2]", &["a".to_string()], "", &[EntityId(2)]),
        "a"
    );
    assert_eq!(choose_entity_name("[1,2]", &[], "", &[EntityId(1)]), "");
}

#[test]
fn test_choose_entity_name_prefers_group_title_for_multi_entity_hits() {
    // A container-group hit carries several entity IDs; the group title
    // (owning type) wins over the first member name.
    assert_eq!(
        choose_entity_name(
            "[1,2]",
            &["new".to_string(), "open".to_string()],
            "OnceCell",
            &[EntityId(1), EntityId(2)],
        ),
        "OnceCell"
    );
    // Single-entity hits still resolve to their own entry.
    assert_eq!(
        choose_entity_name(
            "[1,2]",
            &["new".to_string(), "open".to_string()],
            "OnceCell",
            &[EntityId(2)],
        ),
        "open"
    );
}

#[test]
fn test_choose_entity_name_prefers_bare_name_over_qualified_title() {
    // A dotted group title is retrieval-time ownership qualification
    // (file stem / parent owner), not a display name: multi-entity hits
    // fall back to the first bare per-entity name.
    assert_eq!(
        choose_entity_name(
            "[0,1]",
            &["add".to_string(), "subtract".to_string()],
            "lib.add",
            &[EntityId(0), EntityId(1)],
        ),
        "add"
    );
    // With no bare name available the qualified title is still better
    // than an empty display name.
    assert_eq!(
        choose_entity_name("[0,1]", &[], "lib.add", &[EntityId(0), EntityId(1)],),
        "lib.add"
    );
}

#[test]
fn test_enrich_kinds_single_entity_hit_by_its_own_kind() {
    let mut record = chunk_record(&[7, 8]);
    record.entity_names =
        serde_json::to_string(&["C".to_string(), "m".to_string()]).expect("serialize names");
    record.entity_kinds = serde_json::to_string(&["class".to_string(), "method".to_string()])
        .expect("serialize kinds");
    let records = HashMap::from([("chunk_x".to_string(), record)]);

    // Expanded hit for entity 8 must carry "method", not the group type.
    let result = SearchResult {
        id: "chunk_x".to_string(),
        entity_ids: vec![EntityId(8)],
        kind: "stale".to_string(),
        ..Default::default()
    };
    let mut results = vec![result];
    enrich_results(
        &mut results,
        &records,
        None,
        2000,
        &cce_utils::token_estimation::TokenEstimator::default(),
    );
    assert_eq!(results[0].kind, "method");
}

#[test]
fn test_enrich_kind_falls_back_to_chunk_type_without_kinds() {
    let records = HashMap::from([("chunk_x".to_string(), chunk_record(&[7]))]);
    let result = SearchResult {
        id: "chunk_x".to_string(),
        entity_ids: vec![EntityId(7)],
        kind: "stale".to_string(),
        ..Default::default()
    };
    let mut results = vec![result];
    enrich_results(
        &mut results,
        &records,
        None,
        2000,
        &cce_utils::token_estimation::TokenEstimator::default(),
    );
    // Legacy rows carry no kinds list; the chunk-level type ("unknown"
    // from the test helper) is kept instead of an empty string.
    assert_eq!(results[0].kind, "unknown");
}

fn write_source(dir: &std::path::Path, rel: &str, body: &str) {
    let file = dir.join(rel);
    std::fs::create_dir_all(file.parent().expect("parent")).expect("create dir");
    std::fs::write(&file, body).expect("write source");
}

#[test]
fn materialize_downgrades_over_budget_body_to_reference() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_source(
        dir.path(),
        "src/big.rs",
        &"let value = compute();\n".repeat(400),
    );

    let result = SearchResult {
        id: "chunk_big".to_string(),
        ..Default::default()
    };
    let records = HashMap::from([(
        "chunk_big".to_string(),
        ChunkRecord::new(
            "chunk_big".to_string(),
            "src/big.rs".to_string(),
            "code".to_string(),
            0,
            399,
        ),
    )]);
    let mut results = vec![result];
    enrich_results(
        &mut results,
        &records,
        Some(dir.path()),
        50,
        &cce_utils::token_estimation::TokenEstimator::default(),
    );

    assert_eq!(
        results[0].content_state,
        ContentState::Reference(DowngradeReason::OverLimit)
    );
    assert!(
        results[0]
            .content
            .contains("<reference path=\"src/big.rs\" lines=\"1-400\"")
    );
    assert!(results[0].content.contains("reason=\"over_limit\""));
    assert_eq!(results[0].start_line, 1);
    assert_eq!(results[0].end_line, 400);
}

#[test]
fn materialize_narrows_over_budget_group_to_hit_chunk() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_source(
        dir.path(),
        "src/mixed.rs",
        &(0..60)
            .map(|i| format!("source line {i} with filler words"))
            .collect::<Vec<_>>()
            .join("\n"),
    );

    // Two chunks share one segment: the hit covers 3 lines, the group
    // covers the whole file and exceeds the budget.
    let mut hit = ChunkRecord::new(
        "chunk_hit".to_string(),
        "src/mixed.rs".to_string(),
        "code".to_string(),
        10,
        12,
    );
    hit.segment_id = "group_1".to_string();
    let mut sibling = ChunkRecord::new(
        "chunk_sibling".to_string(),
        "src/mixed.rs".to_string(),
        "code".to_string(),
        0,
        59,
    );
    sibling.segment_id = "group_1".to_string();
    let records = HashMap::from([
        ("chunk_hit".to_string(), hit),
        ("chunk_sibling".to_string(), sibling),
    ]);
    let result = SearchResult {
        id: "chunk_hit".to_string(),
        ..Default::default()
    };
    let mut results = vec![result];
    enrich_results(
        &mut results,
        &records,
        Some(dir.path()),
        50,
        &cce_utils::token_estimation::TokenEstimator::default(),
    );

    assert_eq!(results[0].content_state, ContentState::Full);
    assert_eq!(results[0].start_line, 11);
    assert_eq!(results[0].end_line, 13);
    assert!(results[0].content.contains("source line 11"));
    assert!(!results[0].content.contains("source line 0"));
    assert!(
        results[0].metadata.contains_key("group_narrowed"),
        "narrowing must be recorded, got {:?}",
        results[0].metadata
    );
}

#[test]
fn materialize_missing_file_becomes_reference() {
    let dir = tempfile::tempdir().expect("tempdir");
    let result = SearchResult {
        id: "chunk_gone".to_string(),
        ..Default::default()
    };
    let records = HashMap::from([(
        "chunk_gone".to_string(),
        ChunkRecord::new(
            "chunk_gone".to_string(),
            "src/gone.rs".to_string(),
            "code".to_string(),
            3,
            9,
        ),
    )]);
    let mut results = vec![result];
    enrich_results(
        &mut results,
        &records,
        Some(dir.path()),
        2000,
        &cce_utils::token_estimation::TokenEstimator::default(),
    );

    assert_eq!(
        results[0].content_state,
        ContentState::Reference(DowngradeReason::FileMissing)
    );
    assert!(
        results[0]
            .content
            .contains("<reference path=\"src/gone.rs\" lines=\"4-10\"")
    );
    assert!(results[0].content.contains("reason=\"file_missing\""));
}

#[test]
fn materialize_keeps_body_within_budget() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_source(dir.path(), "src/small.rs", "fn a() {}\nfn b() {}\n");

    let result = SearchResult {
        id: "chunk_small".to_string(),
        ..Default::default()
    };
    let records = HashMap::from([(
        "chunk_small".to_string(),
        ChunkRecord::new(
            "chunk_small".to_string(),
            "src/small.rs".to_string(),
            "code".to_string(),
            0,
            1,
        ),
    )]);
    let mut results = vec![result];
    enrich_results(
        &mut results,
        &records,
        Some(dir.path()),
        2000,
        &cce_utils::token_estimation::TokenEstimator::default(),
    );

    assert_eq!(results[0].content_state, ContentState::Full);
    assert_eq!(results[0].content, "fn a() {}\nfn b() {}");
    assert_eq!(results[0].start_line, 1);
    assert_eq!(results[0].end_line, 2);
}

#[test]
fn materialize_unknown_hit_without_record_downgrades_honestly() {
    let result = SearchResult {
        id: "group_9_bm25_0".to_string(),
        file_path: "src/lib.rs".to_string(),
        ..Default::default()
    };
    let records = HashMap::new();
    let mut results = vec![result];
    enrich_results(
        &mut results,
        &records,
        None,
        2000,
        &cce_utils::token_estimation::TokenEstimator::default(),
    );

    assert_eq!(
        results[0].content_state,
        ContentState::Reference(DowngradeReason::ChunkMissing)
    );
    assert!(
        results[0]
            .content
            .contains("<reference path=\"src/lib.rs\"")
    );
}

#[test]
fn materialize_missing_chunk_record_downgrades_honestly() {
    let score = 2.0;
    let result = SearchResult {
        id: "group_1_bm25_0".to_string(),
        file_path: "src/lib.rs".to_string(),
        score,
        original_score: score,
        ..Default::default()
    };
    let records = HashMap::new();
    let mut results = vec![result];
    enrich_results(
        &mut results,
        &records,
        None,
        2000,
        &cce_utils::token_estimation::TokenEstimator::default(),
    );

    assert_eq!(
        results[0].content_state,
        ContentState::Reference(DowngradeReason::ChunkMissing)
    );
    assert!(!results[0].content.is_empty());
    assert!(
        results[0]
            .content
            .contains("<reference path=\"src/lib.rs\"")
    );
    assert!((results[0].score - score).abs() < f32::EPSILON);
}

#[test]
fn to_one_based_line_translates_stored_rows() {
    assert_eq!(to_one_based_line(0), 1);
    assert_eq!(to_one_based_line(3), 4);
    assert_eq!(to_one_based_line(9), 10);
    assert_eq!(to_one_based_line(-1), 1);
}

#[test]
fn materialize_missing_chunk_record_keeps_existing_body() {
    let result = SearchResult {
        id: "group_1_bm25_0".to_string(),
        file_path: "src/lib.rs".to_string(),
        content: "already present".to_string(),
        content_state: ContentState::Full,
        ..Default::default()
    };
    let records = HashMap::new();
    let mut results = vec![result];
    enrich_results(
        &mut results,
        &records,
        None,
        2000,
        &cce_utils::token_estimation::TokenEstimator::default(),
    );

    assert_eq!(results[0].content_state, ContentState::Full);
    assert_eq!(results[0].content, "already present");
}
