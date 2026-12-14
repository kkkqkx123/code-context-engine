use std::sync::Arc;

use super::super::StorageCoordinator;
use super::reembed::build_reembed_points;
use super::{StagedVectorWrite, VectorStageCounters};
use crate::index::vector_store::VectorStore;
use cce_config::modules::LocalVectorConfig;
use cce_parser::ast_to_nl::chunker::{
    ChunkMetadata, ChunkPath, ChunkedResult, CodeSpecificMetadata,
};
use cce_storage_common::metadb::{
    ChunkRecord, EntityDetailMapping, EntityRecord, WorkUnitCheckpointRecord, WorkUnitStatus,
};
use cce_storage_common::{MetadataStorage, Payload, VectorPoint};
use cce_storage_vector_local::LocalVectorStore;
use cce_types::OperationKind;
use cce_types::ast_to_nl::FileCategory;
use cce_types::entity::{EntityId, EntityKind};
use cce_types::{Language, Span};

use super::super::{WriteFailureInjector, WriteFailurePoint};
use crate::CheckpointManager;
use crate::operation::checkpoint::CreateCheckpointParams;

#[tokio::test]
async fn build_storage_data_rejects_vector_count_mismatch() {
    let chunk = ChunkedResult::new(
        "chunk-a".to_string(),
        "source-a".to_string(),
        ChunkPath::Embedding,
        0,
        1,
    );
    let storage = StorageCoordinator::new(7)
        .expect("valid project ID")
        .with_project_group_id("project-7-root");
    let chunks = [&chunk];
    let embeddings: [Vec<f32>; 0] = [];

    let err = storage
        .build_storage_data(&chunks, &embeddings, &std::collections::HashMap::new())
        .await
        .expect_err("mismatched vector count must fail instead of truncating");
    assert!(
        err.to_string()
            .contains("embedder returned 0 vectors for 1 chunks"),
        "unexpected error: {err}"
    );
}

#[tokio::test]
async fn storage_mapping_uses_the_actual_scoped_qdrant_point_id() {
    let mut chunk = ChunkedResult::new(
        "shared-chunk".to_string(),
        "shared-source".to_string(),
        ChunkPath::Embedding,
        0,
        1,
    );
    chunk.text = "embedded content".to_string();
    chunk.metadata = ChunkMetadata::for_code(
        "src/lib.rs".to_string(),
        Span::default(),
        Language::Rust,
        CodeSpecificMetadata {
            content_entity_ids: vec![EntityId(42)],
            entity_kind: EntityKind::Function,
            ..Default::default()
        },
    );
    let storage = StorageCoordinator::new(7)
        .expect("valid project ID")
        .with_project_group_id("project-7-root");
    let chunks = [&chunk];
    let embeddings = [vec![0.25_f32, 0.75_f32]];

    let (points, _, mappings) = storage
        .build_storage_data(&chunks, &embeddings, &std::collections::HashMap::new())
        .await
        .expect("build storage data");

    assert_eq!(points.len(), 1);
    assert_eq!(points[0].id, "project-7-root::0::shared-chunk");
    assert_eq!(mappings.len(), 1);
    assert_eq!(
        mappings[0].get_qdrant_point_ids(),
        vec!["project-7-root::0::shared-chunk"]
    );
}

#[tokio::test]
async fn build_storage_data_stores_entity_id_and_segment_id_in_payload() {
    let mut chunk = ChunkedResult::new(
        "shared-chunk".to_string(),
        "shared-source".to_string(),
        ChunkPath::Embedding,
        0,
        1,
    );
    chunk.text = "embedded content".to_string();
    chunk.metadata = ChunkMetadata::for_code(
        "src/lib.rs".to_string(),
        Span::default(),
        Language::Rust,
        CodeSpecificMetadata {
            content_entity_ids: vec![EntityId(42)],
            entity_kind: EntityKind::Function,
            ..Default::default()
        },
    );
    chunk.metadata.segment_id = "shared-source".to_string();

    let storage = StorageCoordinator::new(7)
        .expect("valid project ID")
        .with_project_group_id("project-7-root");
    let chunks = [&chunk];
    let embeddings = [vec![0.25_f32, 0.75_f32]];

    let (points, _, _) = storage
        .build_storage_data(&chunks, &embeddings, &std::collections::HashMap::new())
        .await
        .expect("build storage data");

    assert_eq!(points.len(), 1);
    let payload = &points[0].payload;

    assert_eq!(payload.entity_ids, Some(vec![42]));
    assert_eq!(payload.segment_id, Some("shared-source".to_string()));
}

#[tokio::test]
async fn build_storage_data_document_chunk_segment_id_no_entity() {
    let mut chunk = ChunkedResult::new(
        "doc-chunk".to_string(),
        "doc-source".to_string(),
        ChunkPath::Embedding,
        0,
        1,
    );
    chunk.text = "document content".to_string();
    chunk.metadata.segment_id = "doc-source".to_string();

    let storage = StorageCoordinator::new(7)
        .expect("valid project ID")
        .with_project_group_id("project-7-root");
    let chunks = [&chunk];
    let embeddings = [vec![0.3_f32, 0.7_f32]];

    let (points, _, _) = storage
        .build_storage_data(&chunks, &embeddings, &std::collections::HashMap::new())
        .await
        .expect("build storage data");

    assert_eq!(points.len(), 1);
    let payload = &points[0].payload;

    assert_eq!(payload.entity_ids, None);
    assert_eq!(payload.segment_id, Some("doc-source".to_string()));
}

#[tokio::test]
async fn build_storage_data_fills_empty_segment_id_with_chunk_id() {
    let mut chunk = ChunkedResult::new(
        "external_emb_0".to_string(),
        "external".to_string(),
        ChunkPath::Embedding,
        0,
        1,
    );
    chunk.text = "plugin content".to_string();
    chunk.metadata.segment_id = String::new();

    let storage = StorageCoordinator::new(7)
        .expect("valid project ID")
        .with_project_group_id("project-7-root");
    let chunks = [&chunk];
    let embeddings = [vec![0.3_f32, 0.7_f32]];

    let (points, _, _) = storage
        .build_storage_data(&chunks, &embeddings, &std::collections::HashMap::new())
        .await
        .expect("build storage data");

    assert_eq!(points.len(), 1);
    assert_eq!(
        points[0].payload.segment_id,
        Some("external_emb_0".to_string()),
        "empty segment_id must fall back to the raw chunk id"
    );
}

fn stored_record(id: &str) -> (ChunkRecord, u8) {
    (
        ChunkRecord::new(
            id.to_string(),
            "src/lib.rs".to_string(),
            format!("content of {id}"),
            0,
            9,
        )
        .with_project_id(7)
        .with_epoch(3)
        .with_batch_id(11)
        .with_entity_ids_json("[42]".to_string())
        .with_segment_id(format!("group_{id}"))
        .with_test_status(1)
        .with_test_source(2),
        FileCategory::Code.as_u8(),
    )
}

#[test]
fn build_reembed_points_reconstructs_payload_from_records() {
    let record = stored_record("g1_emb_0");
    let records = [record];
    let points = build_reembed_points(
        records.iter().zip([&vec![0.1_f32, 0.9_f32]]),
        "project-7-root",
    );

    assert_eq!(points.len(), 1);
    let point = &points[0];
    assert_eq!(point.id, "project-7-root::3::g1_emb_0");
    assert_eq!(point.payload.segment_id.as_deref(), Some("group_g1_emb_0"));
    assert_eq!(point.payload.category, Some(FileCategory::Code));
    assert_eq!(point.payload.epoch, Some(3));
    assert_eq!(point.payload.batch_id, Some(11));
    assert_eq!(point.payload.entity_ids, Some(vec![42]));
    assert_eq!(point.payload.test, Some(true));
    assert_eq!(point.payload.source_id, "g1_emb_0");
}

#[test]
fn build_reembed_points_falls_back_to_chunk_id_segment() {
    let (mut record, category) = stored_record("g1_emb_1");
    record.segment_id = String::new();
    let records = [(record, category)];
    let points = build_reembed_points(records.iter().zip([&vec![0.5_f32; 2]]), "g");

    assert_eq!(points[0].payload.segment_id, Some("g1_emb_1".to_string()));
}

#[tokio::test]
async fn reembed_vectors_without_embedder_reports_error() {
    let storage = StorageCoordinator::new(7)
        .expect("valid project ID")
        .with_project_group_id("project-7-root");
    let records = [stored_record("a")];
    let error = storage
        .reembed_vectors_from_records(&records, 8)
        .await
        .expect_err("pending records without an embedder must surface an error");
    assert!(
        error.to_string().contains("embedder is not configured"),
        "unexpected error: {error}"
    );
}

fn staging_store() -> (tempfile::TempDir, Arc<LocalVectorStore>) {
    let dir = tempfile::TempDir::new().expect("vector temp dir");
    let config = LocalVectorConfig {
        vector_size: 2,
        ..Default::default()
    };
    let store =
        Arc::new(LocalVectorStore::open_at(dir.path(), &config).expect("open local vector store"));
    (dir, store)
}

fn staging_point(id: &str) -> VectorPoint {
    VectorPoint::new(
        id.to_string(),
        vec![0.1, 0.2],
        Payload::new("src/lib.rs".to_string()),
    )
}

#[test]
fn staged_write_merges_mappings_and_tracks_capacity() {
    let (_dir, store) = staging_store();
    let mut staged = StagedVectorWrite::new(VectorStore::local(store));
    let counters = VectorStageCounters::default();
    let (chunk_a, _) = stored_record("chunk-a");
    let (chunk_b, _) = stored_record("chunk-b");
    let mapping_a = EntityDetailMapping::new(42).with_qdrant_point_ids(&["a".to_string()]);
    let mapping_b = EntityDetailMapping::new(42).with_qdrant_point_ids(&["b".to_string()]);

    staged.push(
        vec![staging_point("a")],
        vec![chunk_a],
        vec![mapping_a],
        Some("hash-a".to_string()),
        &counters,
    );
    staged.push(
        vec![staging_point("b")],
        vec![chunk_b],
        vec![mapping_b],
        Some("hash-b".to_string()),
        &counters,
    );

    assert_eq!(staged.pending_points(), 2, "both points stay buffered");
    assert_eq!(staged.entity_mappings.len(), 1, "one row per entity");
    assert_eq!(
        staged.entity_mappings[0].get_qdrant_point_ids(),
        vec!["a".to_string(), "b".to_string()],
        "point IDs from both microbatches are merged in order"
    );
    assert_eq!(staged.take_hashes(), vec!["hash-a", "hash-b"]);
    let snapshot = counters.snapshot();
    assert_eq!(snapshot.chunk_rows, 2);
    assert_eq!(snapshot.entity_mappings, 2);
    assert_eq!(snapshot.staged_records_max, 3, "two chunks and one mapping");
}

#[tokio::test]
async fn staged_write_commits_points_and_metadata_at_threshold() {
    let (_dir, vector_store) = staging_store();
    let metadata = crate::index::in_memory_metadata_store().expect("metadata store");
    metadata
        .ensure_project(7, "/root")
        .await
        .expect("register project before metadata writes");
    metadata
        .files_record_hashes(7, 3, &[("src/lib.rs".to_string(), "hash".to_string())])
        .await
        .expect("seed file row for mapping foreign key");
    let file = metadata
        .file_by_path(7, "src/lib.rs")
        .await
        .expect("read seeded file")
        .expect("seeded file exists");
    let entity = EntityRecord {
        id: 0,
        name: "seed".to_string(),
        kind: "function".to_string(),
        file_id: file.id,
        signature: None,
        span_start_row: None,
        span_end_row: None,
        span_start_column: None,
        span_end_column: None,
        span_start_byte: None,
        span_end_byte: None,
        scoped_name: None,
        overload_discriminator: String::new(),
        depth: None,
        parent_id: None,
        metadata: None,
        parameters_json: None,
        return_type: None,
        doc_comment: None,
        modifiers_json: None,
        project_id: 7,
        epoch: 3,
        batch_id: 1,
        rank: 0.0,
    };
    let entity_ids = metadata
        .entities_insert_returning_ids(&[entity])
        .await
        .expect("seed entity row for mapping foreign key");
    let entity_id = entity_ids.first().copied().expect("entity id returned");
    let storage = StorageCoordinator::new(7)
        .expect("valid project ID")
        .with_local(vector_store)
        .with_metadata_store(metadata.clone());
    let mut staged = StagedVectorWrite::new(
        storage
            .vector()
            .cloned()
            .expect("configured vector backend"),
    );
    let counters = VectorStageCounters::default();
    let (chunk, _) = stored_record("chunk-window");
    let mapping = EntityDetailMapping::new(entity_id)
        .with_project_id(7)
        .with_epoch(3)
        .with_qdrant_point_ids(&["point-window".to_string()]);
    let points: Vec<_> = (0..512)
        .map(|index| staging_point(&format!("point-{index}")))
        .collect();

    staged.push(points, vec![chunk], vec![mapping], None, &counters);
    assert!(staged.is_full(), "512 points fill one aggregation window");
    storage
        .commit_staged_vectors(&mut staged)
        .await
        .expect("commit staged vector window");

    assert!(staged.is_empty(), "commit clears the whole window");
    let stored = metadata
        .mappings_by_entity(7, entity_id, 3)
        .await
        .expect("read committed mapping")
        .expect("mapping row exists after commit");
    assert_eq!(
        stored.get_qdrant_point_ids(),
        vec!["point-window".to_string()]
    );
    assert!(
        storage.vector_stage_metrics().metadata_nanos > 0,
        "metadata commit is attributed to the vector stage"
    );
}

fn failure_work_unit(op: &str, hash: &str) -> WorkUnitCheckpointRecord {
    WorkUnitCheckpointRecord {
        id: None,
        project_id: 7,
        operation_id: op.to_string(),
        stage: "embedding_generation".to_string(),
        target_epoch: 3,
        work_unit_hash: hash.to_string(),
        status: WorkUnitStatus::Running,
        item_count: 1,
        created_at: chrono::Utc::now().to_rfc3339(),
        updated_at: chrono::Utc::now().to_rfc3339(),
    }
}

async fn failure_fixture(
    vector_store: Arc<LocalVectorStore>,
    metadata: crate::index::MetadataStore,
    injector: Arc<WriteFailureInjector>,
    op: &str,
) -> (StorageCoordinator, CheckpointManager) {
    let cm = CheckpointManager::new_for_project(7, metadata.clone());
    cm.create_checkpoint(CreateCheckpointParams {
        operation_id: op,
        operation_type: OperationKind::FullIndex,
        root_dir: "/root",
        total_files: 1,
        batch_size: 1,
        file_list_hash: "hash",
    })
    .await
    .expect("create checkpoint for failure fixture");
    cm.insert_work_units(&[failure_work_unit(op, "hash-fail")])
        .await
        .expect("insert running work unit");
    let test_cm = CheckpointManager::new_for_project(7, metadata.clone());
    let storage = StorageCoordinator::new(7)
        .expect("valid project ID")
        .with_project_group_id("project-7-root")
        .with_local(vector_store)
        .with_metadata_store(metadata)
        .with_checkpoint_manager(Arc::new(cm), op.to_string())
        .with_test_write_failure(injector);
    (storage, test_cm)
}

#[tokio::test]
async fn vector_failure_before_flush_keeps_work_unit_running() {
    let (_dir, vector_store) = staging_store();
    let metadata = crate::index::in_memory_metadata_store().expect("metadata store");
    metadata
        .ensure_project(7, "/root")
        .await
        .expect("register project");
    let injector = Arc::new(WriteFailureInjector::default());
    injector.arm(WriteFailurePoint::VectorBeforeFlush, 1);
    let (storage, cm) = failure_fixture(
        vector_store.clone(),
        metadata,
        injector.clone(),
        "vector-pre-flush",
    )
    .await;
    let mut staged = StagedVectorWrite::new(
        storage
            .vector()
            .cloned()
            .expect("configured vector backend"),
    );
    let counters = VectorStageCounters::default();
    staged.push(
        vec![staging_point("point-before-flush")],
        Vec::new(),
        Vec::new(),
        Some("hash-fail".to_string()),
        &counters,
    );

    storage
        .commit_staged_vectors(&mut staged)
        .await
        .expect_err("flush boundary failure must propagate");
    let unit = cm
        .get_work_unit_by_hash("vector-pre-flush", "embedding_generation", "hash-fail")
        .await
        .expect("read work unit")
        .expect("work unit exists");
    assert_eq!(
        unit.status,
        WorkUnitStatus::Running,
        "a failure before flush must not advance the checkpoint"
    );

    injector.arm(WriteFailurePoint::VectorBeforeFlush, 0);
    storage
        .commit_staged_vectors(&mut staged)
        .await
        .expect("retry publishes the buffered window");
    let unit = cm
        .get_work_unit_by_hash("vector-pre-flush", "embedding_generation", "hash-fail")
        .await
        .expect("read work unit")
        .expect("work unit exists");
    assert_eq!(unit.status, WorkUnitStatus::Committed, "retry commits");
}

#[tokio::test]
async fn vector_failure_before_work_units_keeps_derived_data_unmarked() {
    let (_dir, vector_store) = staging_store();
    let metadata = crate::index::in_memory_metadata_store().expect("metadata store");
    metadata
        .ensure_project(7, "/root")
        .await
        .expect("register project");
    metadata
        .files_record_hashes(7, 3, &[("src/lib.rs".to_string(), "hash".to_string())])
        .await
        .expect("seed file row");
    let file = metadata
        .file_by_path(7, "src/lib.rs")
        .await
        .expect("read seeded file")
        .expect("seeded file exists");
    let entity_ids = metadata
        .entities_insert_returning_ids(&[EntityRecord {
            id: 0,
            name: "seed".to_string(),
            kind: "function".to_string(),
            file_id: file.id,
            signature: None,
            span_start_row: None,
            span_end_row: None,
            span_start_column: None,
            span_end_column: None,
            span_start_byte: None,
            span_end_byte: None,
            scoped_name: None,
            overload_discriminator: String::new(),
            depth: None,
            parent_id: None,
            metadata: None,
            parameters_json: None,
            return_type: None,
            doc_comment: None,
            modifiers_json: None,
            project_id: 7,
            epoch: 3,
            batch_id: 1,
            rank: 0.0,
        }])
        .await
        .expect("seed entity");
    let entity_id = entity_ids.first().copied().expect("entity id returned");
    let injector = Arc::new(WriteFailureInjector::default());
    injector.arm(WriteFailurePoint::VectorBeforeWorkUnits, 1);
    let (storage, cm) = failure_fixture(
        vector_store.clone(),
        metadata.clone(),
        injector.clone(),
        "vector-post-flush",
    )
    .await;
    let mut staged = StagedVectorWrite::new(
        storage
            .vector()
            .cloned()
            .expect("configured vector backend"),
    );
    let counters = VectorStageCounters::default();
    let (chunk, _) = stored_record("chunk-post-flush");
    let mapping = EntityDetailMapping::new(entity_id)
        .with_project_id(7)
        .with_epoch(4)
        .with_qdrant_point_ids(&["point-post-flush".to_string()]);
    staged.push(
        vec![staging_point("point-post-flush")],
        vec![chunk],
        vec![mapping],
        Some("hash-fail".to_string()),
        &counters,
    );

    storage
        .commit_staged_vectors(&mut staged)
        .await
        .expect_err("post-flush boundary failure must propagate");
    let unit = cm
        .get_work_unit_by_hash("vector-post-flush", "embedding_generation", "hash-fail")
        .await
        .expect("read work unit")
        .expect("work unit exists");
    assert_eq!(unit.status, WorkUnitStatus::Running);
    assert!(
        metadata
            .mappings_by_entity(7, entity_id, 4)
            .await
            .expect("read mapping")
            .is_some(),
        "derived metadata is durable before the work-unit marker"
    );

    injector.arm(WriteFailurePoint::VectorBeforeWorkUnits, 0);
    storage
        .commit_staged_vectors(&mut staged)
        .await
        .expect("retry publishes derived metadata");
    let unit = cm
        .get_work_unit_by_hash("vector-post-flush", "embedding_generation", "hash-fail")
        .await
        .expect("read work unit")
        .expect("work unit exists");
    assert_eq!(unit.status, WorkUnitStatus::Committed);
    assert!(
        metadata
            .mappings_by_entity(7, entity_id, 4)
            .await
            .expect("read mapping")
            .is_some(),
        "retry must restore the mapping"
    );
}
