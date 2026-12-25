use super::RelationRuntime;
use super::relation_publisher::*;
use cce_codegraph::index::snapshot_loader::RelationSnapshotLoader;
use cce_orchestrator::index::{
    ContractFactWrite, ContractGeneration, MetadataStore, in_memory_metadata_store,
};
use cce_orchestrator::index::{RelationPublication, RelationSnapshotPublisher};
use cce_storage_common::MetadataStorage;
use cce_storage_common::metadb::ContractFactRecord;
use cce_types::{CanonicalRelationSnapshot, CanonicalSnapshotArtifact, SnapshotDelta};
use std::sync::Arc;

use cce_codegraph::index::snapshot_query::{
    SnapshotEntityQueryOps, SnapshotFileQueryOps, SnapshotRelationQueryOps, SnapshotSymbolQueryOps,
};
use cce_codegraph::index::{LayeredSnapshotIndex, RelationSnapshotIndex};
use cce_storage_common::metadb::NewProjectRecord;
use cce_types::relation::CallContext;
use cce_types::{
    CanonicalEntity, CanonicalFile, CanonicalRelation, CanonicalRelationTarget, EntityKind,
    RelationType, Span, StableSymbolKey,
};

async fn setup_store() -> MetadataStore {
    let store = in_memory_metadata_store().expect("in-memory store should open");
    store
        .project_insert(&NewProjectRecord::new(
            "test".to_string(),
            "/tmp/test".to_string(),
        ))
        .await
        .expect("test project should be inserted");
    store.for_project(1).expect("project scope should open")
}

fn snapshot() -> CanonicalRelationSnapshot {
    let caller = StableSymbolKey::new("src/main.rs", "caller", EntityKind::Function, "fn caller()");
    let callee = StableSymbolKey::new("src/lib.rs", "callee", EntityKind::Function, "fn callee()");
    let mut snapshot = CanonicalRelationSnapshot::new("test-config".to_string());
    snapshot.files = vec![
        CanonicalFile {
            path: "src/main.rs".to_string(),
            language: "rust".to_string(),
            input_hash: "main".to_string(),
            file_size: 10,
            imports: Vec::new(),
            exports: Vec::new(),
        },
        CanonicalFile {
            path: "src/lib.rs".to_string(),
            language: "rust".to_string(),
            input_hash: "lib".to_string(),
            file_size: 10,
            imports: Vec::new(),
            exports: Vec::new(),
        },
    ];
    snapshot.entities = vec![
        CanonicalEntity {
            key: caller.clone(),
            entity_id: Some(1),
            name: "caller".to_string(),
            signature: "fn caller()".to_string(),
            parameters: Vec::new(),
            return_type: None,
            span: Span::default(),
            depth: 0,
            parent: None,
            doc_comment: None,
            modifiers: Vec::new(),
            attributes: Default::default(),
            metadata: Default::default(),
            is_stdlib: false,
            stdlib_category: None,
            subtype: None,
        },
        CanonicalEntity {
            key: callee.clone(),
            entity_id: Some(2),
            name: "callee".to_string(),
            signature: "fn callee()".to_string(),
            parameters: Vec::new(),
            return_type: None,
            span: Span::default(),
            depth: 0,
            parent: None,
            doc_comment: None,
            modifiers: Vec::new(),
            attributes: Default::default(),
            metadata: Default::default(),
            is_stdlib: false,
            stdlib_category: None,
            subtype: None,
        },
    ];
    snapshot.relations.push(CanonicalRelation {
        caller,
        target: CanonicalRelationTarget::Internal { key: callee },
        raw_target: "callee".to_string(),
        relation_type: RelationType::DirectCall,
        span: Span::default(),
        stdlib_category: None,
        overload_signature: None,
        callee_symbol: None,
        owner_type: None,
        call_context: Default::default(),
        call_frequency: 1,
        cfg_condition: None,
    });
    snapshot
}

/// Build the in-memory index matching `snapshot()`.
fn snapshot_index(snapshot: &CanonicalRelationSnapshot) -> cce_codegraph::index::RelationIndex {
    RelationSnapshotLoader::load_canonical(snapshot).expect("test snapshot should load")
}

/// Layered base view over `snapshot`'s in-memory index (empty chain).
fn test_layered_base(snapshot: &CanonicalRelationSnapshot) -> LayeredSnapshotIndex {
    LayeredSnapshotIndex::new(Arc::new(RelationSnapshotIndex::from_index_shared(
        &snapshot_index(snapshot),
    )))
}

/// Layered base view over an already-built in-memory index (empty chain).
fn test_layered_base_from_index(
    index: &cce_codegraph::index::RelationIndex,
) -> LayeredSnapshotIndex {
    LayeredSnapshotIndex::new(Arc::new(RelationSnapshotIndex::from_index_shared(index)))
}

fn published_artifact(snapshot: &CanonicalRelationSnapshot) -> CanonicalSnapshotArtifact {
    CanonicalSnapshotArtifact::from_snapshot(snapshot, Default::default())
        .expect("test artifact should build")
}

#[tokio::test]
async fn cas_rejects_concurrent_publish_with_stale_base_epoch() {
    let store = setup_store().await;
    let runtime = Arc::new(RelationRuntime::new(1));
    let publisher = ServerRelationSnapshotPublisher::new(store.clone(), runtime.clone());

    // First publish (no CAS) — succeeds.
    let first_snapshot = snapshot();
    let first = publisher
        .publish(1, "operation-a", &published_artifact(&first_snapshot), None)
        .await
        .expect("first snapshot should publish");

    // Second publish with a stale base_epoch — must be rejected.
    let mut stale = snapshot();
    stale.base_relation_epoch = Some(0); // active_epoch is now first.relation_epoch
    let err = publisher
        .publish(1, "operation-b", &published_artifact(&stale), None)
        .await
        .expect_err("stale base_epoch should be rejected");
    assert!(
        err.to_string().contains("Epoch conflict"),
        "error should mention epoch conflict, got: {err}"
    );

    // Active epoch must still point to the first publish.
    assert_eq!(
        store
            .project_meta_get_int(1, "active_relation_epoch")
            .await
            .expect("active epoch should be readable"),
        first.relation_epoch
    );
}

#[tokio::test]
async fn publish_is_restart_equivalent_and_idempotent() {
    let store = setup_store().await;
    let runtime = Arc::new(RelationRuntime::new(1));
    let publisher = ServerRelationSnapshotPublisher::new(store.clone(), runtime.clone());

    let first_snapshot = snapshot();
    let first = publisher
        .publish(1, "operation-1", &published_artifact(&first_snapshot), None)
        .await
        .expect("complete snapshot should publish");
    let second_snapshot = snapshot();
    let second = publisher
        .publish(
            1,
            "operation-1",
            &published_artifact(&second_snapshot),
            None,
        )
        .await
        .expect("same operation should be idempotent");
    assert_eq!(first.relation_epoch, second.relation_epoch);
    assert_eq!(
        store
            .project_meta_get_int(1, "active_relation_epoch")
            .await
            .expect("active epoch should be readable"),
        first.relation_epoch
    );
    assert_eq!(runtime.get_relation_epoch().await, first.relation_epoch);

    let live = runtime
        .get_snapshot()
        .await
        .expect("runtime snapshot should be published")
        .index
        .clone();
    let cold = RelationSnapshotLoader::load(&store, 1, first.relation_epoch)
        .expect("active epoch should cold-load");
    assert_eq!(live.function_count(), cold.function_count());
    assert_eq!(
        live.resolved_relation_count(),
        cold.resolved_relation_count()
    );
    assert_eq!(live.compute_fingerprint(), cold.compute_fingerprint());

    let callee = live
        .get_entity_id_by_symbol_key(&StableSymbolKey::new(
            "src/lib.rs",
            "callee",
            EntityKind::Function,
            "fn callee()",
        ))
        .expect("callee should exist");
    assert_eq!(
        live.get_callers_by_callee_entity(callee),
        cold.get_callers_by_callee_entity(callee)
    );
}

#[tokio::test]
async fn delta_publish_is_immediately_visible_to_runtime_queries() {
    let store = setup_store().await;
    let runtime = Arc::new(RelationRuntime::new(1));
    let publisher = ServerRelationSnapshotPublisher::new(store.clone(), runtime.clone());

    let base_snapshot = snapshot();
    let base = publisher
        .publish(
            1,
            "operation-base",
            &published_artifact(&base_snapshot),
            None,
        )
        .await
        .expect("base snapshot should publish");

    // Build a delta: remove the existing internal edge, add a new entity
    // in a new file plus an edge from the existing caller to it.
    let new_entity_id = cce_types::EntityId(3);
    let new_key = StableSymbolKey::new(
        "src/extra.rs",
        "extra_fn",
        EntityKind::Function,
        "fn extra_fn()",
    );
    let delta = SnapshotDelta {
        epoch: base.relation_epoch + 1,
        base_epoch: base.relation_epoch,
        config_fingerprint: "test-config".to_string(),
        removed_files: Vec::new(),
        added_files: vec![cce_types::FileInfo {
            id: "src/extra.rs".to_string(),
            path: "src/extra.rs".to_string(),
            language: "rust".to_string(),
            file_hash: "extra".to_string(),
            file_size: 5,
            modified_time: 0,
            parse_status: cce_types::entity::ParseStatus::Success,
            parse_errors: Vec::new(),
            parse_version: 1,
            entity_count: 1,
            relation_count: 1,
            export_count: 0,
            import_count: 0,
            depends_on: Vec::new(),
        }],
        removed_entities: Vec::new(),
        added_entities: vec![cce_types::AddedEntity {
            entity: cce_types::Entity {
                id: new_entity_id,
                kind: EntityKind::Function,
                name: "extra_fn".to_string(),
                signature: "fn extra_fn()".to_string(),
                parameters: Vec::new(),
                return_type: None,
                span: Span::default(),
                depth: 0,
                parent: None,
                children: Vec::new(),
                doc_comment: None,
                modifiers: Vec::new(),
                attributes: Default::default(),
                metadata: Default::default(),
                is_stdlib: false,
                stdlib_category: None,
                subtype: None,
            },
            symbol_key: new_key.clone(),
            file_path: "src/extra.rs".to_string(),
        }],
        removed_relations: vec![cce_types::ResolvedRelation {
            caller: cce_types::EntityId(1),
            callee_id: Some(cce_types::EntityId(2)),
            callee_name: "callee".to_string(),
            relation_type: RelationType::DirectCall,
            span: Span::default(),
            is_external: false,
            external_type: None,
            callee_symbol: None,
            stdlib_category: None,
            owner_type: None,
            call_context: CallContext::Direct,
            overload_signature: None,
            call_frequency: 1,
            cfg_condition: None,
        }],
        added_relations: vec![cce_types::ResolvedRelation {
            caller: cce_types::EntityId(1),
            callee_id: Some(new_entity_id),
            callee_name: "extra_fn".to_string(),
            relation_type: RelationType::DirectCall,
            span: Span::default(),
            is_external: false,
            external_type: None,
            callee_symbol: None,
            stdlib_category: None,
            owner_type: None,
            call_context: CallContext::Direct,
            overload_signature: None,
            call_frequency: 1,
            cfg_condition: None,
        }],
        import_diffs: Vec::new(),
        export_diffs: Vec::new(),
        file_relation_diffs: Vec::new(),
        relation_edges_dropped_unbounded: 0,
        dependency_diffs: Vec::new(),
        renamed_entities: Vec::new(),
    };
    let publication = publisher
        .publish_delta(
            1,
            "operation-delta",
            delta.clone(),
            // Hot path: supply the in-process layered base (as the
            // hot-update relation base cache would) so the publisher skips
            // the SQLite reload and validates scoped.
            Some(test_layered_base(&base_snapshot)),
            None,
        )
        .await
        .expect("delta should publish");

    // Immediately query through the runtime: the delta must be visible.
    let runtime_snapshot = runtime
        .get_snapshot()
        .await
        .expect("runtime snapshot should be published");
    assert_eq!(runtime_snapshot.relation_epoch, publication.relation_epoch);
    let live = runtime_snapshot.index.clone();

    // Old edge gone, new entity + edge visible with full identity.
    assert_eq!(
        live.get_callers_by_callee_entity(cce_types::EntityId(2)),
        Vec::<cce_types::EntityId>::new()
    );
    assert_eq!(
        live.get_callers_by_callee_entity(new_entity_id),
        vec![cce_types::EntityId(1)]
    );
    assert_eq!(
        live.get_entity_id_by_stable_symbol_id(&new_key.stable_id().0),
        Some(new_entity_id)
    );
    assert_eq!(
        live.get_file_path_by_entity(new_entity_id),
        Some("src/extra.rs".to_string())
    );
    assert!(live.contains_file("src/extra.rs"));
    // Delta chain replay from SQLite reconstructs the same merged graph.
    let cold = RelationSnapshotLoader::load(&store, 1, publication.relation_epoch)
        .expect("delta chain should cold-load");
    assert_eq!(live.compute_fingerprint(), cold.compute_fingerprint());

    // A delta that leaves a dangling internal target is rejected before
    // persisting: publish a fresh base (caller -> callee edge intact),
    // then remove the callee entity WITHOUT removing the edge.
    let base2_snapshot = snapshot();
    let base2 = publisher
        .publish(
            1,
            "operation-base-2",
            &published_artifact(&base2_snapshot),
            None,
        )
        .await
        .expect("second base snapshot should publish");
    assert!(base2.relation_epoch > publication.relation_epoch);
    let dangling = SnapshotDelta {
        epoch: base2.relation_epoch + 1,
        base_epoch: base2.relation_epoch,
        config_fingerprint: "test-config".to_string(),
        removed_files: vec!["src/lib.rs".to_string()],
        added_files: Vec::new(),
        removed_entities: vec![cce_types::EntityId(2)],
        added_entities: Vec::new(),
        removed_relations: Vec::new(),
        added_relations: Vec::new(),
        import_diffs: Vec::new(),
        export_diffs: Vec::new(),
        file_relation_diffs: Vec::new(),
        relation_edges_dropped_unbounded: 0,
        dependency_diffs: Vec::new(),
        renamed_entities: Vec::new(),
    };
    let error = publisher
        .publish_delta(1, "operation-dangling", dangling, None, None)
        .await
        .expect_err("dangling delta must be rejected");
    assert!(
        error.to_string().contains("failed scoped validation"),
        "error should mention scoped validation, got: {error}"
    );
    // Active epoch must remain on the previous valid publication.
    assert_eq!(
        store
            .project_meta_get_int(1, "active_relation_epoch")
            .await
            .expect("active epoch should be readable"),
        base2.relation_epoch
    );
}

#[tokio::test]
async fn cold_path_delta_publish_is_scoped_without_full_merge() {
    let store = setup_store().await;
    let runtime = Arc::new(RelationRuntime::new(1));
    let publisher = ServerRelationSnapshotPublisher::new(store.clone(), runtime.clone());

    let base_snapshot = snapshot();
    let base = publisher
        .publish(
            1,
            "operation-base",
            &published_artifact(&base_snapshot),
            None,
        )
        .await
        .expect("base snapshot should publish");

    // A delta with both an addition and a removal, published through the
    // cold path (base=None, base only available from SQLite). The cold
    // path must NOT merge the full graph via `detached_clone` + `apply_delta`
    // just to re-validate it — scoped validation against the read-only
    // layered base covers every invariant a delta can violate  This
    // pins the "no detached clone on the publish path" guarantee end-to-end.
    let new_entity_id = cce_types::EntityId(3);
    let new_key = StableSymbolKey::new(
        "src/extra.rs",
        "extra_fn",
        EntityKind::Function,
        "fn extra_fn()",
    );
    let delta = SnapshotDelta {
        epoch: base.relation_epoch + 1,
        base_epoch: base.relation_epoch,
        config_fingerprint: "test-config".to_string(),
        removed_files: Vec::new(),
        added_files: vec![cce_types::FileInfo {
            id: "src/extra.rs".to_string(),
            path: "src/extra.rs".to_string(),
            language: "rust".to_string(),
            file_hash: "extra".to_string(),
            file_size: 5,
            modified_time: 0,
            parse_status: cce_types::entity::ParseStatus::Success,
            parse_errors: Vec::new(),
            parse_version: 1,
            entity_count: 1,
            relation_count: 1,
            export_count: 0,
            import_count: 0,
            depends_on: Vec::new(),
        }],
        removed_entities: Vec::new(),
        added_entities: vec![cce_types::AddedEntity {
            entity: cce_types::Entity {
                id: new_entity_id,
                kind: EntityKind::Function,
                name: "extra_fn".to_string(),
                signature: "fn extra_fn()".to_string(),
                parameters: Vec::new(),
                return_type: None,
                span: Span::default(),
                depth: 0,
                parent: None,
                children: Vec::new(),
                doc_comment: None,
                modifiers: Vec::new(),
                attributes: Default::default(),
                metadata: Default::default(),
                is_stdlib: false,
                stdlib_category: None,
                subtype: None,
            },
            symbol_key: new_key.clone(),
            file_path: "src/extra.rs".to_string(),
        }],
        removed_relations: vec![cce_types::ResolvedRelation {
            caller: cce_types::EntityId(1),
            callee_id: Some(cce_types::EntityId(2)),
            callee_name: "callee".to_string(),
            relation_type: RelationType::DirectCall,
            span: Span::default(),
            is_external: false,
            external_type: None,
            callee_symbol: None,
            stdlib_category: None,
            owner_type: None,
            call_context: CallContext::Direct,
            overload_signature: None,
            call_frequency: 1,
            cfg_condition: None,
        }],
        added_relations: vec![cce_types::ResolvedRelation {
            caller: cce_types::EntityId(1),
            callee_id: Some(new_entity_id),
            callee_name: "extra_fn".to_string(),
            relation_type: RelationType::DirectCall,
            span: Span::default(),
            is_external: false,
            external_type: None,
            callee_symbol: None,
            stdlib_category: None,
            owner_type: None,
            call_context: CallContext::Direct,
            overload_signature: None,
            call_frequency: 1,
            cfg_condition: None,
        }],
        import_diffs: Vec::new(),
        export_diffs: Vec::new(),
        file_relation_diffs: Vec::new(),
        relation_edges_dropped_unbounded: 0,
        dependency_diffs: Vec::new(),
        renamed_entities: Vec::new(),
    };
    let publication = publisher
        .publish_delta(1, "operation-cold-delta", delta, None, None)
        .await
        .expect("cold-path delta should publish");

    let runtime_snapshot = runtime
        .get_snapshot()
        .await
        .expect("runtime snapshot should be published");
    assert_eq!(runtime_snapshot.relation_epoch, publication.relation_epoch);
    let live = runtime_snapshot.index.clone();

    // The merged projection (base + delta) is fully queryable: old edge
    // gone, new entity + edge present.
    assert_eq!(
        live.get_callers_by_callee_entity(cce_types::EntityId(2)),
        Vec::<cce_types::EntityId>::new()
    );
    assert_eq!(
        live.get_callers_by_callee_entity(new_entity_id),
        vec![cce_types::EntityId(1)]
    );
    assert_eq!(
        live.get_entity_id_by_stable_symbol_id(&new_key.stable_id().0),
        Some(new_entity_id)
    );
    assert!(live.contains_file("src/extra.rs"));
    // Replaying from SQLite reconstructs the same merged graph.
    let cold = RelationSnapshotLoader::load(&store, 1, publication.relation_epoch)
        .expect("delta chain should cold-load");
    assert_eq!(live.compute_fingerprint(), cold.compute_fingerprint());
}

#[tokio::test]
async fn chain_hot_publish_merges_accumulated_deltas_for_runtime() {
    let store = setup_store().await;
    let runtime = Arc::new(RelationRuntime::new(1));
    let publisher = ServerRelationSnapshotPublisher::new(store.clone(), runtime.clone());

    let base_snapshot = snapshot();
    let base = publisher
        .publish(
            1,
            "operation-base",
            &published_artifact(&base_snapshot),
            None,
        )
        .await
        .expect("base snapshot should publish");

    // Delta 1: add extra.rs / extra_fn, rewire the caller edge to it.
    let extra_id = cce_types::EntityId(3);
    let extra_key = StableSymbolKey::new(
        "src/extra.rs",
        "extra_fn",
        EntityKind::Function,
        "fn extra_fn()",
    );
    let delta1 = SnapshotDelta {
        epoch: base.relation_epoch + 1,
        base_epoch: base.relation_epoch,
        config_fingerprint: "test-config".to_string(),
        removed_files: Vec::new(),
        added_files: vec![cce_types::FileInfo {
            id: "src/extra.rs".to_string(),
            path: "src/extra.rs".to_string(),
            language: "rust".to_string(),
            file_hash: "extra".to_string(),
            file_size: 5,
            modified_time: 0,
            parse_status: cce_types::entity::ParseStatus::Success,
            parse_errors: Vec::new(),
            parse_version: 1,
            entity_count: 1,
            relation_count: 1,
            export_count: 0,
            import_count: 0,
            depends_on: Vec::new(),
        }],
        removed_entities: Vec::new(),
        added_entities: vec![cce_types::AddedEntity {
            entity: cce_types::Entity {
                id: extra_id,
                kind: EntityKind::Function,
                name: "extra_fn".to_string(),
                signature: "fn extra_fn()".to_string(),
                parameters: Vec::new(),
                return_type: None,
                span: Span::default(),
                depth: 0,
                parent: None,
                children: Vec::new(),
                doc_comment: None,
                modifiers: Vec::new(),
                attributes: Default::default(),
                metadata: Default::default(),
                is_stdlib: false,
                stdlib_category: None,
                subtype: None,
            },
            symbol_key: extra_key.clone(),
            file_path: "src/extra.rs".to_string(),
        }],
        removed_relations: vec![cce_types::ResolvedRelation {
            caller: cce_types::EntityId(1),
            callee_id: Some(cce_types::EntityId(2)),
            callee_name: "callee".to_string(),
            relation_type: RelationType::DirectCall,
            span: Span::default(),
            is_external: false,
            external_type: None,
            callee_symbol: None,
            stdlib_category: None,
            owner_type: None,
            call_context: CallContext::Direct,
            overload_signature: None,
            call_frequency: 1,
            cfg_condition: None,
        }],
        added_relations: vec![cce_types::ResolvedRelation {
            caller: cce_types::EntityId(1),
            callee_id: Some(extra_id),
            callee_name: "extra_fn".to_string(),
            relation_type: RelationType::DirectCall,
            span: Span::default(),
            is_external: false,
            external_type: None,
            callee_symbol: None,
            stdlib_category: None,
            owner_type: None,
            call_context: CallContext::Direct,
            overload_signature: None,
            call_frequency: 1,
            cfg_condition: None,
        }],
        import_diffs: Vec::new(),
        export_diffs: Vec::new(),
        file_relation_diffs: Vec::new(),
        relation_edges_dropped_unbounded: 0,
        dependency_diffs: Vec::new(),
        renamed_entities: Vec::new(),
    };

    // Publish delta1 for real: this advances the active epoch to 2, so the
    // layered base below can legally serve a follow-up delta at epoch 3.
    publisher
        .publish_delta(
            1,
            "operation-delta-1",
            delta1.clone(),
            Some(test_layered_base(&base_snapshot)),
            None,
        )
        .await
        .expect("delta1 should publish");

    // The in-process base cache has already accumulated delta1: the
    // layered base handed to the publisher carries a non-empty chain
    // (R9: 6.4b chain non-empty merge path).
    let mut layered = test_layered_base(&base_snapshot);
    layered.deltas.push(Arc::new(delta1.clone()));

    // Delta 2: drop extra_fn, add extra2_fn in a new file.
    let extra2_id = cce_types::EntityId(4);
    let extra2_key = StableSymbolKey::new(
        "src/extra2.rs",
        "extra2_fn",
        EntityKind::Function,
        "fn extra2_fn()",
    );
    let delta2 = SnapshotDelta {
        epoch: delta1.epoch + 1,
        base_epoch: delta1.epoch,
        config_fingerprint: "test-config".to_string(),
        removed_files: vec!["src/extra.rs".to_string()],
        added_files: vec![cce_types::FileInfo {
            id: "src/extra2.rs".to_string(),
            path: "src/extra2.rs".to_string(),
            language: "rust".to_string(),
            file_hash: "extra2".to_string(),
            file_size: 5,
            modified_time: 0,
            parse_status: cce_types::entity::ParseStatus::Success,
            parse_errors: Vec::new(),
            parse_version: 1,
            entity_count: 1,
            relation_count: 1,
            export_count: 0,
            import_count: 0,
            depends_on: Vec::new(),
        }],
        removed_entities: vec![extra_id],
        added_entities: vec![cce_types::AddedEntity {
            entity: cce_types::Entity {
                id: extra2_id,
                kind: EntityKind::Function,
                name: "extra2_fn".to_string(),
                signature: "fn extra2_fn()".to_string(),
                parameters: Vec::new(),
                return_type: None,
                span: Span::default(),
                depth: 0,
                parent: None,
                children: Vec::new(),
                doc_comment: None,
                modifiers: Vec::new(),
                attributes: Default::default(),
                metadata: Default::default(),
                is_stdlib: false,
                stdlib_category: None,
                subtype: None,
            },
            symbol_key: extra2_key.clone(),
            file_path: "src/extra2.rs".to_string(),
        }],
        removed_relations: vec![cce_types::ResolvedRelation {
            caller: cce_types::EntityId(1),
            callee_id: Some(extra_id),
            callee_name: "extra_fn".to_string(),
            relation_type: RelationType::DirectCall,
            span: Span::default(),
            is_external: false,
            external_type: None,
            callee_symbol: None,
            stdlib_category: None,
            owner_type: None,
            call_context: CallContext::Direct,
            overload_signature: None,
            call_frequency: 1,
            cfg_condition: None,
        }],
        added_relations: vec![cce_types::ResolvedRelation {
            caller: cce_types::EntityId(1),
            callee_id: Some(extra2_id),
            callee_name: "extra2_fn".to_string(),
            relation_type: RelationType::DirectCall,
            span: Span::default(),
            is_external: false,
            external_type: None,
            callee_symbol: None,
            stdlib_category: None,
            owner_type: None,
            call_context: CallContext::Direct,
            overload_signature: None,
            call_frequency: 1,
            cfg_condition: None,
        }],
        import_diffs: Vec::new(),
        export_diffs: Vec::new(),
        file_relation_diffs: Vec::new(),
        relation_edges_dropped_unbounded: 0,
        dependency_diffs: Vec::new(),
        renamed_entities: Vec::new(),
    };

    let publication = publisher
        .publish_delta(
            1,
            "operation-chain-delta",
            delta2.clone(),
            Some(layered),
            None,
        )
        .await
        .expect("chain hot publish should merge the accumulated deltas");

    // The runtime projection reflects base + delta1 + delta2.
    let runtime_snapshot = runtime
        .get_snapshot()
        .await
        .expect("runtime snapshot should be published");
    assert_eq!(runtime_snapshot.relation_epoch, publication.relation_epoch);
    let live = runtime_snapshot.index.clone();
    assert_eq!(
        live.get_callers_by_callee_entity(extra_id),
        Vec::<cce_types::EntityId>::new()
    );
    assert_eq!(
        live.get_callers_by_callee_entity(extra2_id),
        vec![cce_types::EntityId(1)]
    );
    assert!(!live.contains_file("src/extra.rs"));
    assert!(live.contains_file("src/extra2.rs"));

    // Full chain replay reconstructs the same merged graph.
    let cold = RelationSnapshotLoader::load(&store, 1, publication.relation_epoch)
        .expect("delta chain should cold-load");
    assert_eq!(live.compute_fingerprint(), cold.compute_fingerprint());
}

#[tokio::test]
async fn delta_with_provided_base_is_rejected_by_scoped_validation() {
    let store = setup_store().await;
    let runtime = Arc::new(RelationRuntime::new(1));
    let publisher = ServerRelationSnapshotPublisher::new(store.clone(), runtime.clone());

    let base_snapshot = snapshot();
    let base_index = Arc::new(snapshot_index(&base_snapshot));
    let base = publisher
        .publish(
            1,
            "operation-base",
            &published_artifact(&base_snapshot),
            None,
        )
        .await
        .expect("base snapshot should publish");

    // Remove the callee entity without scheduling the caller's edge for
    // removal: the scoped validation (hot path with a provided base) must
    // catch the dangling reference before persisting.
    let dangling = SnapshotDelta {
        epoch: base.relation_epoch + 1,
        base_epoch: base.relation_epoch,
        config_fingerprint: "test-config".to_string(),
        removed_files: Vec::new(),
        added_files: Vec::new(),
        removed_entities: vec![cce_types::EntityId(2)],
        added_entities: Vec::new(),
        removed_relations: Vec::new(),
        added_relations: Vec::new(),
        import_diffs: Vec::new(),
        export_diffs: Vec::new(),
        file_relation_diffs: Vec::new(),
        relation_edges_dropped_unbounded: 0,
        dependency_diffs: Vec::new(),
        renamed_entities: Vec::new(),
    };
    let error = publisher
        .publish_delta(
            1,
            "operation-dangling-hot",
            dangling,
            Some(test_layered_base_from_index(&base_index)),
            None,
        )
        .await
        .expect_err("dangling delta with provided base must be rejected");
    assert!(
        error.to_string().contains("failed scoped validation"),
        "error should mention scoped validation, got: {error}"
    );
    // A delta with an added relation targeting a nonexistent entity is
    // likewise rejected by the scoped validation.
    let missing_target = SnapshotDelta {
        epoch: base.relation_epoch + 1,
        base_epoch: base.relation_epoch,
        config_fingerprint: "test-config".to_string(),
        removed_files: Vec::new(),
        added_files: Vec::new(),
        removed_entities: Vec::new(),
        added_entities: Vec::new(),
        removed_relations: Vec::new(),
        added_relations: vec![cce_types::ResolvedRelation {
            caller: cce_types::EntityId(1),
            callee_id: Some(cce_types::EntityId(99)),
            callee_name: "ghost".to_string(),
            relation_type: RelationType::DirectCall,
            span: Span::default(),
            is_external: false,
            external_type: None,
            callee_symbol: None,
            stdlib_category: None,
            owner_type: None,
            call_context: CallContext::Direct,
            overload_signature: None,
            call_frequency: 1,
            cfg_condition: None,
        }],
        import_diffs: Vec::new(),
        export_diffs: Vec::new(),
        file_relation_diffs: Vec::new(),
        relation_edges_dropped_unbounded: 0,
        dependency_diffs: Vec::new(),
        renamed_entities: Vec::new(),
    };
    let error = publisher
        .publish_delta(1, "operation-ghost", missing_target, None, None)
        .await
        .expect_err("added relation with missing internal target must be rejected");
    assert!(
        error.to_string().contains("failed scoped validation"),
        "error should mention scoped validation, got: {error}"
    );
    assert_eq!(
        store
            .project_meta_get_int(1, "active_relation_epoch")
            .await
            .expect("active epoch should be readable"),
        base.relation_epoch
    );
}

/// Append `count` pure-add deltas on top of `base`, one new file and
/// entity per delta, chaining epochs.
async fn publish_add_deltas(
    publisher: &ServerRelationSnapshotPublisher,
    base: &RelationPublication,
    count: i64,
) {
    for i in 0..count {
        let path = format!("src/extra{i}.rs");
        let name = format!("extra{i}_fn");
        let delta = SnapshotDelta {
            epoch: base.relation_epoch + 1 + i,
            base_epoch: base.relation_epoch + i,
            config_fingerprint: "test-config".to_string(),
            removed_files: Vec::new(),
            added_files: vec![cce_types::FileInfo {
                id: path.clone(),
                path: path.clone(),
                language: "rust".to_string(),
                file_hash: format!("extra{i}"),
                file_size: 5,
                modified_time: 0,
                parse_status: cce_types::entity::ParseStatus::Success,
                parse_errors: Vec::new(),
                parse_version: 1,
                entity_count: 1,
                relation_count: 0,
                export_count: 0,
                import_count: 0,
                depends_on: Vec::new(),
            }],
            removed_entities: Vec::new(),
            added_entities: vec![cce_types::AddedEntity {
                entity: cce_types::Entity {
                    id: cce_types::EntityId(3 + i as u64),
                    kind: EntityKind::Function,
                    name: name.clone(),
                    signature: format!("fn {name}()"),
                    parameters: Vec::new(),
                    return_type: None,
                    span: Span::default(),
                    depth: 0,
                    parent: None,
                    children: Vec::new(),
                    doc_comment: None,
                    modifiers: Vec::new(),
                    attributes: Default::default(),
                    metadata: Default::default(),
                    is_stdlib: false,
                    stdlib_category: None,
                    subtype: None,
                },
                symbol_key: StableSymbolKey::new(&path, &name, EntityKind::Function, "fn f()"),
                file_path: path.clone(),
            }],
            removed_relations: Vec::new(),
            added_relations: Vec::new(),
            import_diffs: Vec::new(),
            export_diffs: Vec::new(),
            file_relation_diffs: Vec::new(),
            relation_edges_dropped_unbounded: 0,
            dependency_diffs: Vec::new(),
            renamed_entities: Vec::new(),
        };
        publisher
            .publish_delta(1, &format!("operation-delta-{i}"), delta, None, None)
            .await
            .expect("add delta should publish");
    }
}

#[tokio::test]
async fn maybe_compact_merges_delta_chain_at_threshold() {
    let store = setup_store().await;
    let runtime = Arc::new(RelationRuntime::new(1));
    let publisher = ServerRelationSnapshotPublisher::new(store.clone(), runtime.clone());

    let base_snapshot = snapshot();
    let base = publisher
        .publish(
            1,
            "operation-base",
            &published_artifact(&base_snapshot),
            None,
        )
        .await
        .expect("base snapshot should publish");

    // Cross max_chain_length (10) of the default compaction config.
    publish_add_deltas(&publisher, &base, 10).await;
    assert!(
        publisher
            .needs_compaction(1, &CompactionConfig::default())
            .await
            .expect("threshold check should read the chain"),
        "chain must cross the compaction threshold"
    );

    let active_before = store
        .project_meta_get_int(1, "active_relation_epoch")
        .await
        .expect("active epoch should be readable");
    publisher
        .maybe_compact(1)
        .await
        .expect("compaction should succeed");
    let active_after = store
        .project_meta_get_int(1, "active_relation_epoch")
        .await
        .expect("active epoch should be readable");
    assert!(
        active_after > active_before,
        "compaction must advance the epoch"
    );
    assert_eq!(runtime.get_relation_epoch().await, active_after);

    // The chain is reset by the merge: a second call is a no-op.
    assert!(
        !publisher
            .needs_compaction(1, &CompactionConfig::default())
            .await
            .expect("threshold check should read the chain"),
        "compaction must reset the delta chain"
    );
    publisher
        .maybe_compact(1)
        .await
        .expect("no-op compaction should succeed");

    // Cold load reconstructs the merged graph including all added files.
    let cold = RelationSnapshotLoader::load(&store, 1, active_after)
        .expect("compacted epoch should cold-load");
    let live = runtime
        .get_snapshot()
        .await
        .expect("runtime snapshot should be published")
        .index
        .clone();
    assert_eq!(live.compute_fingerprint(), cold.compute_fingerprint());
    for i in 0..10 {
        assert!(
            cold.contains_file(&format!("src/extra{i}.rs")),
            "compacted snapshot must retain extra{i}.rs"
        );
    }
}

#[tokio::test]
async fn maybe_compact_defers_while_candidate_building() {
    let store = setup_store().await;
    let runtime = Arc::new(RelationRuntime::new(1));
    let publisher = ServerRelationSnapshotPublisher::new(store.clone(), runtime.clone());

    let base_snapshot = snapshot();
    let base = publisher
        .publish(
            1,
            "operation-base",
            &published_artifact(&base_snapshot),
            None,
        )
        .await
        .expect("base snapshot should publish");
    publish_add_deltas(&publisher, &base, 10).await;

    // An in-flight publication candidate (state = building) must defer
    // the compaction: the candidate's uncommitted manifest references
    // the same epochs, and `delete_manifests_except` would purge it.
    store
        .manifest_begin_building(1, 0, "operation-inflight", None)
        .await
        .expect("building manifest should insert");
    assert!(
        publisher
            .has_project_publication_candidate(1)
            .await
            .expect("candidate check"),
        "the building manifest must be visible"
    );

    let active_before = store
        .project_meta_get_int(1, "active_relation_epoch")
        .await
        .expect("active epoch should be readable");
    publisher
        .maybe_compact(1)
        .await
        .expect("deferred compaction should not fail");
    let active_after = store
        .project_meta_get_int(1, "active_relation_epoch")
        .await
        .expect("active epoch should be readable");
    assert_eq!(
        active_after, active_before,
        "compaction must defer while a candidate is building"
    );
    assert!(
        publisher
            .needs_compaction(1, &CompactionConfig::default())
            .await
            .expect("threshold check should read the chain"),
        "the chain must be left untouched for the next attempt"
    );
}

#[tokio::test]
async fn rebuild_window_serves_active_generation_from_disk() {
    let store = setup_store().await;
    let runtime = Arc::new(RelationRuntime::new(1));
    let publisher = ServerRelationSnapshotPublisher::new(store.clone(), runtime.clone());
    let publication = publisher
        .publish(
            1,
            "operation-before-rebuild",
            &published_artifact(&snapshot()),
            None,
        )
        .await
        .expect("first snapshot should publish");

    let preparation = publisher
        .prepare_full_rebuild(1, "operation-rebuild")
        .await
        .expect("rebuild preparation should succeed");
    assert_eq!(preparation.active_epoch, publication.relation_epoch);
    assert!(preparation.disk_backed);

    let served = runtime
        .get_snapshot()
        .await
        .expect("previous generation stays queryable");
    assert_eq!(served.relation_epoch, publication.relation_epoch);
    assert!(served.index.is_disk_backed());
    assert!(served.index.contains_file("src/main.rs"));
    assert_eq!(
        runtime.get_state().await,
        super::RelationRuntimeState::Updating
    );
    assert!(runtime.get_capability_info().await.relation_rebuilding);
}

#[tokio::test]
async fn rebuild_without_active_generation_exposes_no_snapshot() {
    let store = setup_store().await;
    let runtime = Arc::new(RelationRuntime::new(1));
    runtime
        .publish_snapshot(
            Arc::new(RelationSnapshotIndex::empty()),
            7,
            super::SnapshotIntegrity::Empty,
            None,
        )
        .await;
    let publisher = ServerRelationSnapshotPublisher::new(store, runtime.clone());

    let preparation = publisher
        .prepare_full_rebuild(1, "operation-rebuild")
        .await
        .expect("missing active generation must not fail the build");
    assert_eq!(preparation.active_epoch, 0);
    assert!(runtime.get_snapshot().await.is_none());
    assert_eq!(
        runtime.get_state().await,
        super::RelationRuntimeState::Unloaded
    );
}

#[tokio::test]
async fn rebuild_publish_success_activates_the_new_generation() {
    let store = setup_store().await;
    let runtime = Arc::new(RelationRuntime::new(1));
    let publisher = ServerRelationSnapshotPublisher::new(store.clone(), runtime.clone());
    let first = publisher
        .publish(
            1,
            "operation-before-rebuild",
            &published_artifact(&snapshot()),
            None,
        )
        .await
        .expect("first snapshot should publish");

    publisher
        .prepare_full_rebuild(1, "operation-rebuild")
        .await
        .expect("rebuild preparation should succeed");
    assert!(runtime.get_capability_info().await.relation_rebuilding);

    let rebuilt = publisher
        .publish(
            1,
            "operation-rebuild",
            &published_artifact(&snapshot()),
            None,
        )
        .await
        .expect("rebuild publication should succeed");

    let info = runtime.get_capability_info().await;
    assert!(!info.relation_rebuilding);
    assert!(info.available);
    assert!(rebuilt.relation_epoch > first.relation_epoch);
    assert_eq!(info.relation_epoch, rebuilt.relation_epoch);
    assert_eq!(
        runtime.get_state().await,
        super::RelationRuntimeState::Available
    );
}

#[tokio::test]
async fn rebuild_publish_failure_and_settlement_keep_the_previous_generation() {
    let store = setup_store().await;
    let runtime = Arc::new(RelationRuntime::new(1));
    let publisher = ServerRelationSnapshotPublisher::new(store.clone(), runtime.clone());
    let first = publisher
        .publish(
            1,
            "operation-before-rebuild",
            &published_artifact(&snapshot()),
            None,
        )
        .await
        .expect("first snapshot should publish");

    publisher
        .prepare_full_rebuild(1, "operation-rebuild")
        .await
        .expect("rebuild preparation should succeed");

    // A candidate built from a stale base is rejected before activation.
    let mut stale = snapshot();
    stale.base_relation_epoch = Some(0);
    publisher
        .publish(1, "operation-rebuild", &published_artifact(&stale), None)
        .await
        .expect_err("a stale base epoch must be rejected");

    publisher
        .report_full_rebuild_failure(1, "operation-rebuild", "publish rejected")
        .await
        .expect("settlement must succeed");

    let info = runtime.get_capability_info().await;
    assert!(!info.relation_rebuilding);
    assert!(
        info.available,
        "the previous generation must keep serving queries"
    );
    assert_eq!(info.relation_epoch, first.relation_epoch);
    assert_eq!(
        runtime.get_state().await,
        super::RelationRuntimeState::Degraded
    );
    assert_eq!(runtime.get_metadata().await.failure_count, 1);
}

#[tokio::test]
async fn rebuild_abort_without_publish_leaves_no_rebuild_in_flight() {
    let store = setup_store().await;
    let runtime = Arc::new(RelationRuntime::new(1));
    let publisher = ServerRelationSnapshotPublisher::new(store.clone(), runtime.clone());
    let first = publisher
        .publish(
            1,
            "operation-before-rebuild",
            &published_artifact(&snapshot()),
            None,
        )
        .await
        .expect("first snapshot should publish");

    publisher
        .prepare_full_rebuild(1, "operation-rebuild")
        .await
        .expect("rebuild preparation should succeed");
    publisher
        .report_full_rebuild_failure(1, "operation-rebuild", "batch phase failed")
        .await
        .expect("settlement must succeed");

    let info = runtime.get_capability_info().await;
    assert!(!info.relation_rebuilding);
    assert_eq!(info.relation_epoch, first.relation_epoch);
    assert!(runtime.get_snapshot().await.is_some());

    // A duplicated notification after the rebuild was settled is inert.
    publisher
        .report_full_rebuild_failure(1, "operation-rebuild", "duplicate")
        .await
        .expect("duplicate settlement must succeed");
    assert_eq!(runtime.get_metadata().await.failure_count, 1);
}

/// A contract generation built from one Java controller fact file.
fn test_contract_generation() -> ContractGeneration {
    const CONTROLLER: &str = r#"
package com.example.web;
import org.springframework.web.bind.annotation.*;
@RestController
@RequestMapping("/orders")
public class OrderController {
    @GetMapping("/{id}")
    public OrderRespVO getOrder(@PathVariable Long id) { return null; }
}
"#;
    let facts = cce_contract::extract_file(
        "OrderController.java",
        "java",
        CONTROLLER,
        &cce_contract::SemanticConfig::default(),
    );
    let graph = cce_contract::resolve(&facts, &cce_contract::SemanticConfig::default());
    let facts_json = serde_json::to_string(&facts).expect("facts serialize");
    ContractGeneration {
        graph: Arc::new(graph),
        facts: ContractFactWrite::All(vec![ContractFactRecord::new(
            "OrderController.java",
            facts_json,
            facts.len() as u32,
        )]),
    }
}

#[tokio::test]
async fn published_contract_graph_is_persisted_with_its_epoch() {
    let store = setup_store().await;
    let runtime = Arc::new(RelationRuntime::new(1));
    let publisher = ServerRelationSnapshotPublisher::new(store.clone(), runtime.clone());

    let published = publisher
        .publish(
            1,
            "operation-contract",
            &published_artifact(&snapshot()),
            Some(test_contract_generation()),
        )
        .await
        .expect("publish with a contract graph");

    let stored = store
        .contract_graph(1, published.relation_epoch)
        .await
        .expect("graph read")
        .expect("the graph is persisted with the epoch");
    assert!(!stored.nodes.is_empty(), "route nodes are persisted");
    assert_eq!(
        stored.schema_version,
        cce_types::CONTRACT_GRAPH_SCHEMA_VERSION
    );

    let facts = store
        .contract_facts(1, published.relation_epoch)
        .await
        .expect("facts read");
    assert_eq!(facts.len(), 1, "per-file facts are persisted");
    assert!(
        store
            .contract_graph_published(1, published.relation_epoch)
            .await
            .expect("publication check"),
        "the epoch is marked as carrying a published contract graph"
    );
}

#[tokio::test]
async fn delta_without_a_contract_payload_keeps_the_base_graph_visible() {
    let store = setup_store().await;
    let runtime = Arc::new(RelationRuntime::new(1));
    let publisher = ServerRelationSnapshotPublisher::new(store.clone(), runtime.clone());

    let base = publisher
        .publish(
            1,
            "operation-contract-base",
            &published_artifact(&snapshot()),
            Some(test_contract_generation()),
        )
        .await
        .expect("base publish");

    let delta = SnapshotDelta {
        epoch: base.relation_epoch + 1,
        base_epoch: base.relation_epoch,
        config_fingerprint: "test-config".to_string(),
        removed_files: Vec::new(),
        added_files: Vec::new(),
        removed_entities: Vec::new(),
        added_entities: Vec::new(),
        removed_relations: Vec::new(),
        added_relations: Vec::new(),
        import_diffs: Vec::new(),
        export_diffs: Vec::new(),
        file_relation_diffs: Vec::new(),
        relation_edges_dropped_unbounded: 0,
        dependency_diffs: Vec::new(),
        renamed_entities: Vec::new(),
    };
    publisher
        .publish_delta(1, "operation-contract-delta", delta, None, None)
        .await
        .expect("delta publish");

    assert!(
        store
            .contract_graph_published(1, base.relation_epoch + 1)
            .await
            .expect("publication check"),
        "a delta without a contract payload carries the base generation's graph rows"
    );
}

#[tokio::test]
async fn compaction_carries_the_active_generation_facts() {
    let store = setup_store().await;
    let runtime = Arc::new(RelationRuntime::new(1));
    let publisher = ServerRelationSnapshotPublisher::new(store.clone(), runtime.clone());

    let base = publisher
        .publish(
            1,
            "operation-compact-base",
            &published_artifact(&snapshot()),
            Some(test_contract_generation()),
        )
        .await
        .expect("base publish");

    let added_source = r#"
@RestController
@RequestMapping("/added")
public class AddedController {
    @GetMapping("/list")
    public String list() { return null; }
}
"#;
    let added_facts = cce_contract::extract_file(
        "AddedController.java",
        "java",
        added_source,
        &cce_contract::SemanticConfig::default(),
    );
    let added_json = serde_json::to_string(&added_facts).expect("added facts serialize");
    let patch = ContractGeneration {
        graph: test_contract_generation().graph,
        facts: ContractFactWrite::Patch(vec![ContractFactRecord::new(
            "AddedController.java",
            added_json,
            added_facts.len() as u32,
        )]),
    };
    let delta = SnapshotDelta {
        epoch: base.relation_epoch + 1,
        base_epoch: base.relation_epoch,
        config_fingerprint: "test-config".to_string(),
        removed_files: Vec::new(),
        added_files: Vec::new(),
        removed_entities: Vec::new(),
        added_entities: Vec::new(),
        removed_relations: Vec::new(),
        added_relations: Vec::new(),
        import_diffs: Vec::new(),
        export_diffs: Vec::new(),
        file_relation_diffs: Vec::new(),
        relation_edges_dropped_unbounded: 0,
        dependency_diffs: Vec::new(),
        renamed_entities: Vec::new(),
    };
    let _delta_publication = publisher
        .publish_delta(1, "operation-compact-delta", delta, None, Some(patch))
        .await
        .expect("delta publish");

    let compacted = publisher
        .compact_project(1, "operation-compact")
        .await
        .expect("compaction");

    let facts = store
        .contract_facts(1, compacted.relation_epoch)
        .await
        .expect("compacted facts");
    let files: Vec<&str> = facts.iter().map(|record| record.file.as_str()).collect();
    assert!(
        files.contains(&"OrderController.java"),
        "base facts survive compaction: {files:?}"
    );
    assert!(
        files.contains(&"AddedController.java"),
        "hot-updated facts survive compaction: {files:?}"
    );
}

#[tokio::test]
async fn rebuild_preparation_reloads_the_persisted_contract_graph() {
    let store = setup_store().await;
    let first = Arc::new(RelationRuntime::new(1));
    let publisher = ServerRelationSnapshotPublisher::new(store.clone(), first.clone());
    publisher
        .publish(
            1,
            "operation-contract-first",
            &published_artifact(&snapshot()),
            Some(test_contract_generation()),
        )
        .await
        .expect("initial publish");

    // A fresh runtime represents a restarted process that only has durable
    // state; rebuild preparation reloads the previous generation including its
    // contract graph.
    let restarted = Arc::new(RelationRuntime::new(1));
    let reloaded = ServerRelationSnapshotPublisher::new(store.clone(), restarted.clone());
    reloaded
        .prepare_full_rebuild(1, "operation-contract-rebuild")
        .await
        .expect("rebuild preparation");

    let snapshot = restarted.get_snapshot().await.expect("reloaded snapshot");
    assert!(
        store
            .contract_graph_published(1, snapshot.relation_epoch)
            .await
            .expect("publication check"),
        "cold reload serves the persisted contract graph of the same epoch"
    );
}
