use super::*;
use crate::index::snapshot_index::RelationSnapshotIndex;
use crate::index::snapshot_query::SnapshotEntityQueryOps;
use cce_types::{EntityKind, RelationType, Span};
use std::collections::HashMap;

/// Helper function to create a test function entity
fn create_test_function_entity(id: u32, name: &str) -> Entity {
    Entity {
        id: EntityId(id.into()),
        kind: EntityKind::Function,
        name: name.to_string(),
        signature: format!("fn {}()", name),
        parameters: Vec::new(),
        return_type: None,
        span: Span::default(),
        depth: 0,
        parent: None,
        children: Vec::new(),
        doc_comment: None,
        modifiers: Vec::new(),
        attributes: HashMap::new(),
        metadata: HashMap::new(),
        is_stdlib: false,
        subtype: None,
        stdlib_category: None,
    }
}

#[test]
fn test_new_index() {
    let index = RelationIndex::new();
    assert_eq!(index.function_index.len(), 0);
    assert_eq!(index.resolved_relation_index.len(), 0);
}

#[test]
fn test_clone_shares_runtime_state() {
    let index = RelationIndex::new();
    let shared = index.clone();

    shared
        .function_index
        .insert(EntityId(1), create_test_function_entity(1, "shared"));
    shared
        .dependency_graph
        .add_dependency("caller.rs", "target.rs");

    assert!(index.function_index.contains_key(&EntityId(1)));
    assert_eq!(
        index.dependency_graph.get_dependents("target.rs"),
        vec!["caller.rs"]
    );
}

#[test]
fn test_snapshot_query_index_shares_source_maps() {
    let index = RelationIndex::new();
    index
        .function_index
        .insert(EntityId(1), create_test_function_entity(1, "original"));
    let snapshot = RelationSnapshotIndex::from_index(&index);

    // The snapshot's maps are shared with the source index; queries read
    // them in place without any per-query deep copy.
    assert_eq!(snapshot.function_count(), 1);
    assert_eq!(
        snapshot
            .get_function_by_entity_id(EntityId(1))
            .expect("function should exist")
            .name,
        "original"
    );
    assert!(snapshot.contains_function(EntityId(1)));
}

#[test]
fn test_add_resolved_relation() {
    let index = RelationIndex::new();

    // Add two functions first
    index
        .function_index
        .insert(EntityId(1), create_test_function_entity(1, "func_a"));
    index
        .function_index
        .insert(EntityId(2), create_test_function_entity(2, "func_b"));

    // Add resolved relation (caller -> callee)
    let relation = ResolvedRelation {
        caller: EntityId(1),
        callee_id: Some(EntityId(2)),
        callee_name: "func_b".to_string(),
        relation_type: RelationType::DirectCall,
        span: Span::default(),
        is_external: false,
        external_type: None,
        callee_symbol: None,
        stdlib_category: None,
        owner_type: None,
        call_context: cce_types::relation::CallContext::Direct,
        overload_signature: None,
        call_frequency: 1,
        cfg_condition: None,
    };
    index.add_resolved_relation(relation);

    // Verify forward index
    assert!(index.resolved_relation_index.contains_key(&EntityId(1)));
    let relations = index
        .resolved_relation_index
        .get(&EntityId(1))
        .expect("Should have relations");
    assert_eq!(relations.len(), 1);

    // Verify reverse index: callers_of scans for callee-only entities
    let callers = index.callers_of(EntityId(2));
    assert_eq!(callers.len(), 1);
    assert!(callers.contains(&EntityId(1)));
}

#[test]
fn test_allocate_entity_id_global_uniqueness() {
    let index = RelationIndex::new();

    // Allocate two IDs from a fresh index.
    let id_a = index.allocate_entity_id();
    let id_b = index.allocate_entity_id();
    assert_ne!(id_a, id_b, "allocated IDs must be unique");
    // Verify monotonic growth.
    assert_eq!(id_a.0, 0);
    assert_eq!(id_b.0, 1);

    // Simulate re-loading from an existing snapshot: set the counter past
    // the max known ID, then verify new allocations continue from there.
    index
        .entity_id_counter
        .store(100, std::sync::atomic::Ordering::Relaxed);
    let id_c = index.allocate_entity_id();
    assert_eq!(id_c.0, 100);

    // Verify that two files starting from local ID 0 get distinct global IDs
    // when index_file_core is simulated through entity_id_remaps.
    let local_to_global_a: HashMap<EntityId, EntityId> = [
        (EntityId(0), index.allocate_entity_id()),
        (EntityId(1), index.allocate_entity_id()),
    ]
    .into_iter()
    .collect();
    let local_to_global_b: HashMap<EntityId, EntityId> = [
        (EntityId(0), index.allocate_entity_id()),
        (EntityId(1), index.allocate_entity_id()),
    ]
    .into_iter()
    .collect();

    // Each file's local ID 0 should map to a different global ID.
    assert_ne!(
        local_to_global_a[&EntityId(0)],
        local_to_global_b[&EntityId(0)]
    );
    assert_ne!(
        local_to_global_a[&EntityId(1)],
        local_to_global_b[&EntityId(1)]
    );
    // Global IDs should all be distinct.
    let mut all: Vec<_> = local_to_global_a
        .values()
        .chain(local_to_global_b.values())
        .collect();
    all.sort();
    all.dedup();
    assert_eq!(all.len(), 4, "all four global IDs must be unique");
}

#[tokio::test]
async fn test_concurrent_reparse_allocates_unique_global_ids() {
    let index = RelationIndex::new();

    let mut handles = Vec::new();
    for _ in 0..4 {
        let idx = index.clone();
        handles.push(tokio::spawn(async move {
            let mut ids = Vec::new();
            // Each "file" allocates 3 entity IDs (simulating 3 entities).
            for _ in 0..3 {
                ids.push(idx.allocate_entity_id());
            }
            ids
        }));
    }

    let mut all_ids: Vec<EntityId> = Vec::new();
    for handle in handles {
        let mut ids = handle.await.expect("concurrent task should succeed");
        all_ids.append(&mut ids);
    }

    // All 12 IDs (4 files × 3 entities) must be unique.
    let unique_count = {
        let mut sorted = all_ids.clone();
        sorted.sort();
        sorted.dedup();
        sorted.len()
    };
    assert_eq!(
        unique_count, 12,
        "all concurrently allocated IDs must be unique"
    );
}

/// A conflicting registration is rejected first-wins and recorded once;
/// re-registering the winning entity is idempotent and does not inflate
/// the diagnostic counter.
#[test]
fn symbol_key_conflict_first_wins_and_idempotent() {
    let index = RelationIndex::new();
    let first = create_test_function_entity(1, "dup");
    let second = create_test_function_entity(2, "dup");

    assert!(index.register_symbol_key("a.rs", "dup", &first, EntityId(1)));
    assert!(
        !index.register_symbol_key("a.rs", "dup", &second, EntityId(2)),
        "a different entity under the same key must be rejected"
    );
    assert!(
        index.register_symbol_key("a.rs", "dup", &first, EntityId(1)),
        "re-registering the winning entity is idempotent"
    );
    assert_eq!(
        index.get_entity_id_by_symbol_key(&SymbolKey::new(
            "a.rs",
            "dup",
            EntityKind::Function,
            "fn dup()"
        )),
        Some(EntityId(1)),
        "the first registration wins"
    );

    assert_eq!(
        index
            .diagnostics
            .symbol_key_conflict_count
            .load(Ordering::Relaxed),
        1,
        "only the first collision is counted"
    );
    let guard = index
        .diagnostics
        .symbol_key_conflict_samples
        .lock()
        .expect("samples lock");
    assert_eq!(guard.len(), 1);
    let record = &guard[0];
    assert_eq!(record.file_path, "a.rs");
    assert_eq!(record.scoped_name, "dup");
    assert_eq!(record.kept_entity, 1);
    assert_eq!(record.rejected_entity, 2);
}

/// Duplicates separated by source span (e.g. cfg-gated variants sharing
/// name, kind and signature) each keep their own span-disambiguated key:
/// both register and no conflict is recorded.
#[test]
fn span_separated_duplicates_both_register_without_conflict() {
    let index = RelationIndex::new();
    let mut first = create_test_function_entity(1, "dup");
    first.span.start_byte = 10;
    first.span.end_byte = 20;
    let mut second = create_test_function_entity(2, "dup");
    second.span.start_byte = 30;
    second.span.end_byte = 40;
    // Production registration always follows entity insertion, which is
    // what makes the owner's span available for the separation check.
    index.function_index.insert(EntityId(1), first.clone());
    index.function_index.insert(EntityId(2), second.clone());

    assert!(index.register_symbol_key("a.rs", "dup", &first, EntityId(1)));
    assert!(index.register_symbol_key("a.rs", "dup", &second, EntityId(2)));

    assert_eq!(
        index.get_entity_id_by_symbol_key(&SymbolKey::new(
            "a.rs",
            "dup",
            EntityKind::Function,
            "fn dup()"
        )),
        Some(EntityId(1)),
        "the first registration keeps the plain key"
    );
    assert_eq!(
        index.get_entity_id_by_symbol_key(&SymbolKey::for_entity("a.rs", "dup#30-40", &second)),
        Some(EntityId(2)),
        "the second registration keeps its span key"
    );
    assert_eq!(
        index
            .diagnostics
            .symbol_key_conflict_count
            .load(Ordering::Relaxed),
        0,
        "separable variants are not conflicts"
    );
}

/// The conflict sample buffer is capped; the oldest sample is dropped at
/// capacity while the counter keeps the full total.
#[test]
fn symbol_key_conflict_samples_bounded_capacity() {
    let index = RelationIndex::new();
    let winner = create_test_function_entity(1, "dup");
    assert!(index.register_symbol_key("a.rs", "dup", &winner, EntityId(1)));

    let conflicting_count = SYMBOL_KEY_CONFLICT_SAMPLE_CAP + 2;
    for id in 2..=(conflicting_count + 1) as u32 {
        let entity = create_test_function_entity(id, "dup");
        assert!(
            !index.register_symbol_key("a.rs", "dup", &entity, EntityId(id.into())),
            "registration {id} must conflict"
        );
    }

    assert_eq!(
        index
            .diagnostics
            .symbol_key_conflict_count
            .load(Ordering::Relaxed),
        conflicting_count as u64,
        "the counter keeps the full total"
    );
    let guard = index
        .diagnostics
        .symbol_key_conflict_samples
        .lock()
        .expect("samples lock");
    assert_eq!(guard.len(), SYMBOL_KEY_CONFLICT_SAMPLE_CAP);
    assert_eq!(
        guard[0].rejected_entity, 4u64,
        "the two oldest samples are dropped at capacity"
    );
    assert_eq!(
        guard.back().expect("last sample").rejected_entity,
        (conflicting_count + 1) as u64,
        "the newest sample is retained"
    );
}

/// Conflict diagnostics travel into the canonical snapshot via
/// `build_metadata`, and clearing them leaves the fingerprint unchanged.
#[test]
fn snapshot_carries_conflict_metadata_without_affecting_fingerprint() {
    let index = RelationIndex::new();
    let first = create_test_function_entity(1, "dup");
    let second = create_test_function_entity(2, "dup");
    index.register_symbol_key("a.rs", "dup", &first, EntityId(1));
    index.register_symbol_key("a.rs", "dup", &second, EntityId(2));

    let snapshot = index
        .to_canonical_snapshot(String::new())
        .expect("snapshot must build");
    assert_eq!(snapshot.build_metadata.symbol_key_conflict_count, 1);
    assert_eq!(snapshot.build_metadata.symbol_key_conflict_samples.len(), 1);

    let fingerprint_before = index.compute_fingerprint();
    let index = RelationIndex::new();
    index.register_symbol_key("a.rs", "dup", &first, EntityId(1));
    let fingerprint_after = index.compute_fingerprint();
    assert_eq!(
        fingerprint_before, fingerprint_after,
        "conflict diagnostics must not influence the fingerprint"
    );
    let cleared = index
        .to_canonical_snapshot(String::new())
        .expect("snapshot must build");
    assert_eq!(cleared.fingerprint(), fingerprint_after);
    assert_eq!(cleared.build_metadata.symbol_key_conflict_count, 0);
    assert!(
        cleared
            .build_metadata
            .symbol_key_conflict_samples
            .is_empty()
    );
}

#[test]
fn streamed_artifact_matches_canonical_snapshot_fingerprint() {
    use crate::index::entity_index::EntityIndexOps;
    use crate::index::file_index::FileIndexOps;
    use crate::index::test_support::{internal_edge, unresolved_edge};
    use cce_types::{FileInfo, SnapshotArtifactOptions};

    let index = RelationIndex::new();
    let first = create_test_function_entity(1, "caller");
    let second = create_test_function_entity(2, "callee");
    for (entity, path) in [(&first, "src/a.rs"), (&second, "src/b.rs")] {
        let info = FileInfo {
            id: path.to_string(),
            path: path.to_string(),
            language: "rust".to_string(),
            ..FileInfo::default()
        };
        index.add_file(info);
        index.add_function_with_path(entity.id, entity.clone(), path.to_string());
        index.register_symbol_key(path, &entity.name, entity, entity.id);
    }
    index.add_resolved_relation(internal_edge(
        EntityId(1),
        EntityId(2),
        "callee",
        RelationType::DirectCall,
    ));
    index.add_file_relation(
        "src/a.rs",
        unresolved_edge(EntityId(1), "missing", RelationType::DirectCall),
    );
    index
        .dependency_graph
        .add_dependency("src/a.rs", "src/b.rs");

    let config = "streamed-config".to_string();
    let snapshot = index
        .to_canonical_snapshot(config.clone())
        .expect("canonical snapshot should build");
    let artifact = index
        .build_snapshot_artifact(
            config,
            SnapshotArtifactOptions {
                fingerprint_chunk_bytes: 96,
                max_shard_items: 2,
            },
        )
        .expect("artifact should build");

    assert_eq!(artifact.snapshot_fingerprint(), &snapshot.fingerprint());
    assert_eq!(artifact.input_fingerprint(), &snapshot.input_fingerprint());
    let counts = artifact.counts();
    assert_eq!(counts.files, snapshot.files.len());
    assert_eq!(counts.entities, snapshot.entities.len());
    assert_eq!(counts.relations, snapshot.relations.len());
    assert_eq!(counts.dependencies, snapshot.dependencies.len());
}

#[test]
fn bulk_insert_matches_sequential_insert_under_name_reuse() {
    // Small-scale reproduction of the large-tier stall: every entity shares
    // a handful of names, so each name bucket grows with the entity count
    // and the sequential path scans the whole bucket on every insert.
    let names = ["fn_00000", "fn_00001", "fn_00002"];
    let staged: Vec<(EntityId, Entity)> = (0..3000u32)
        .map(|id| {
            (
                EntityId(id.into()),
                create_test_function_entity(id, names[id as usize % names.len()]),
            )
        })
        .collect();
    let sequential = RelationIndex::new();
    for (id, entity) in staged.clone() {
        sequential.insert_function(id, entity);
    }
    let bulk = RelationIndex::new();
    bulk.insert_functions_bulk(staged);
    for name in names {
        let mut expected = sequential
            .name_index
            .get(name)
            .map(|bucket| bucket.to_vec())
            .unwrap_or_default();
        let mut actual = bulk
            .name_index
            .get(name)
            .map(|bucket| bucket.to_vec())
            .unwrap_or_default();
        expected.sort_by_key(|id| id.0);
        actual.sort_by_key(|id| id.0);
        assert_eq!(actual, expected, "bucket differs for {name}");
    }
    assert_eq!(bulk.function_index.len(), sequential.function_index.len());
}
