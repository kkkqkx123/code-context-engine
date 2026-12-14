use super::*;
use crate::index::vector_store::in_memory_metadata_store;

fn make_operation_checkpoint(
    operation_id: &str,
    operation_type: &str,
    root_dir: &str,
) -> CheckpointRecord {
    CheckpointRecord {
        id: None,
        project_id: 1,
        operation_id: operation_id.to_string(),
        operation_type: operation_type.to_string(),
        root_dir: root_dir.to_string(),
        total_files: 1,
        batch_size: 1,
        current_batch_index: 0,
        current_phase: "Scanning".to_string(),
        file_list_hash: None,
        created_at: chrono::Utc::now().to_rfc3339(),
        updated_at: chrono::Utc::now().to_rfc3339(),
        last_error: None,
        failure_count: 0,
        status: CheckpointStatus::InProgress,
        active_flag: true,
        priority: 1,
        last_heartbeat: None,
        failed_at: None,
    }
}

/// Attaching a summary to an existing parse checkpoint must preserve the
/// parse blob and the record metadata (COALESCE upsert), and both stored
/// payloads must decode back with their variants intact.
#[tokio::test]
async fn summary_attach_preserves_parse_checkpoint() {
    use crate::operation::checkpoint::{
        ParsedCheckpointPayload, decode_parsed_checkpoint, encode_parsed_checkpoint,
    };

    let db = in_memory_metadata_store().expect("in-memory store");
    let manager = CheckpointManager::new_for_project(1, db);
    let operation_id = "op-summary-attach";

    manager
        .create_checkpoint(CreateCheckpointParams {
            operation_id,
            operation_type: OperationKind::HotUpdate,
            root_dir: "/project",
            total_files: 1,
            batch_size: 1,
            file_list_hash: "",
        })
        .await
        .expect("checkpoint created");
    manager
        .create_batch_checkpoint(operation_id, 0, "src/lib.rs", "src/lib.rs", 1)
        .await
        .expect("batch checkpoint created");

    // Parse-checkpoint write path.
    let mut record = manager
        .create_file_checkpoint(operation_id, 0, "src/lib.rs")
        .await
        .expect("file checkpoint created");
    let payload = ParsedCheckpointPayload::Parsed(Box::new(ParsedCheckpointEnvelope::new(
        crate::hot_update::FileChangeType::Modified,
        cce_types::ParsedFile::default(),
    )));
    record.content_hash = Some("hash-1".to_string());
    record.parsed_data = Some(encode_parsed_checkpoint(&payload).expect("encode parse"));
    manager
        .save_file_checkpoint(&record)
        .await
        .expect("parse checkpoint saved");

    // Summary attach path.
    let entries = [(
        "src/lib.rs".to_string(),
        cce_parser::summary::FileSummary::new("src/lib.rs").with_summary("entry"),
        None,
    )];
    persist_summaries_to_checkpoints(&manager, operation_id, 0, &entries, Some("fp-1".into()))
        .await
        .expect("summaries attached");

    let restored = manager
        .get_file_checkpoint(operation_id, "src/lib.rs")
        .await
        .expect("checkpoint read")
        .expect("checkpoint exists");
    assert_eq!(
        restored.content_hash.as_deref(),
        Some("hash-1"),
        "the parse-phase metadata must survive the summary attach"
    );

    let parsed_back =
        decode_parsed_checkpoint(restored.parsed_data.as_deref().expect("parsed data kept"))
            .expect("parse payload decodes");
    assert!(matches!(parsed_back, ParsedCheckpointPayload::Parsed(_)));

    let summary_back =
        decode_summary_checkpoint(restored.summary_data.as_deref().expect("summary attached"))
            .expect("summary payload decodes");
    assert_eq!(summary_back.file_summary.summary_text, "entry");
    assert_eq!(
        summary_back.summary_config_fingerprint.as_deref(),
        Some("fp-1")
    );
}

/// Clearing module progress on an operation's file checkpoints makes a
/// later `read_module_progress` return an empty map.
#[tokio::test]
async fn clear_module_progress_empties_reads() {
    let db = in_memory_metadata_store().expect("in-memory store");
    let manager = CheckpointManager::new_for_project(1, db);
    let operation_id = "op-with-progress";

    manager
        .create_checkpoint(CreateCheckpointParams {
            operation_id,
            operation_type: OperationKind::HotUpdate,
            root_dir: "/project",
            total_files: 1,
            batch_size: 1,
            file_list_hash: "",
        })
        .await
        .expect("checkpoint created");
    manager
        .create_batch_checkpoint(operation_id, 0, "src/lib.rs", "src/lib.rs", 1)
        .await
        .expect("batch checkpoint created");

    let mut record = manager
        .create_file_checkpoint(operation_id, 0, "src/lib.rs")
        .await
        .expect("file checkpoint created");
    record.module_progress = Some(crate::hot_update::progress::write_module_progress(
        &std::collections::HashMap::from([
            ("embedding".to_string(), "fp-1".to_string()),
            ("bm25".to_string(), "fp-2".to_string()),
        ]),
    ));
    record.parsed_data = Some(b"{}".to_vec());
    manager
        .save_file_checkpoint(&record)
        .await
        .expect("file checkpoint saved");

    let restored = manager
        .get_file_checkpoint(operation_id, "src/lib.rs")
        .await
        .expect("checkpoint read")
        .expect("checkpoint exists");
    let progress =
        crate::hot_update::progress::read_module_progress(restored.module_progress.as_deref());
    assert_eq!(progress.len(), 2, "markers must be present before clearing");

    let cleared = manager
        .clear_module_progress(operation_id)
        .await
        .expect("module progress cleared");
    assert_eq!(cleared, 1, "exactly one file checkpoint must be cleared");

    let after = manager
        .get_file_checkpoint(operation_id, "src/lib.rs")
        .await
        .expect("checkpoint read")
        .expect("checkpoint exists");
    let progress =
        crate::hot_update::progress::read_module_progress(after.module_progress.as_deref());
    assert!(
        progress.is_empty(),
        "cleared operation must not expose stale module progress"
    );
}

/// Clearing module progress leaves unrelated operations untouched.
#[tokio::test]
async fn clear_module_progress_is_operation_scoped() {
    let db = in_memory_metadata_store().expect("in-memory store");
    let manager = CheckpointManager::new_for_project(1, db.clone());

    for (operation_id, marker) in [("op-a", "fp-a"), ("op-b", "fp-b")] {
        manager
            .create_checkpoint(CreateCheckpointParams {
                operation_id,
                operation_type: OperationKind::HotUpdate,
                root_dir: "/project",
                total_files: 1,
                batch_size: 1,
                file_list_hash: "",
            })
            .await
            .expect("checkpoint created");
        manager
            .create_batch_checkpoint(operation_id, 0, "src/lib.rs", "src/lib.rs", 1)
            .await
            .expect("batch checkpoint created");
        let mut record = manager
            .create_file_checkpoint(operation_id, 0, "src/lib.rs")
            .await
            .expect("file checkpoint created");
        record.module_progress = Some(format!("{{\"bm25\":\"{marker}\"}}"));
        record.parsed_data = Some(b"{}".to_vec());
        manager
            .save_file_checkpoint(&record)
            .await
            .expect("file checkpoint saved");
    }

    let cleared = manager
        .clear_module_progress("op-a")
        .await
        .expect("module progress cleared");
    assert_eq!(cleared, 1);

    let op_b = manager
        .get_file_checkpoint("op-b", "src/lib.rs")
        .await
        .expect("checkpoint read")
        .expect("checkpoint exists");
    assert!(
        op_b.module_progress
            .as_deref()
            .is_some_and(|json| json.contains("fp-b")),
        "the other operation's markers must be preserved"
    );
}

/// Recovery of an in_progress checkpoint must filter by both operation
/// type and root directory: a hot-update resume must never adopt the
/// unfinished checkpoint of a full-index operation or of another root.
#[tokio::test]
async fn validate_and_recover_checkpoint_filters_type_and_root() {
    let db = in_memory_metadata_store().expect("in-memory store");
    let manager = CheckpointManager::new_for_project(1, db.clone());

    for checkpoint in [
        make_operation_checkpoint("hot-root-a", "hot_update", "/root/a"),
        make_operation_checkpoint("full-root-a", "full_index", "/root/a"),
        make_operation_checkpoint("hot-root-b", "hot_update", "/root/b"),
        make_operation_checkpoint("done-hot", "hot_update", "/root/a"),
    ] {
        db.checkpoint_create(1, &checkpoint)
            .await
            .expect("checkpoint inserted");
    }

    let mut done = manager
        .get_checkpoint("done-hot")
        .await
        .expect("checkpoint read")
        .expect("checkpoint exists");
    done.status = CheckpointStatus::Completed;
    manager
        .update_checkpoint_status(&done.operation_id, CheckpointStatus::Completed)
        .await
        .expect("completed checkpoint marked");

    // Only the hot_update checkpoint of the same root is recovered.
    let recovered = manager
        .validate_and_recover_checkpoint("new-op", OperationKind::HotUpdate, "/root/a")
        .await
        .expect("recovery query succeeds");
    let recovered = recovered.expect("a matching checkpoint must be found");
    assert_eq!(recovered.operation_id, "hot-root-a");

    // A different root must not adopt the full-index checkpoint.
    let other_root = manager
        .validate_and_recover_checkpoint("new-op", OperationKind::HotUpdate, "/root/b")
        .await
        .expect("recovery query succeeds");
    assert_eq!(
        other_root
            .expect("root-b checkpoint must be found")
            .operation_id,
        "hot-root-b"
    );

    // Full-index recovery is separate from hot-update recovery.
    let full = manager
        .validate_and_recover_checkpoint("new-op", OperationKind::FullIndex, "/root/a")
        .await
        .expect("recovery query succeeds");
    assert_eq!(
        full.expect("full-index checkpoint must be found")
            .operation_id,
        "full-root-a"
    );
}

/// The batch work-unit interfaces must cover empty input, project
/// scoping, and the bulk Running-to-Committed transition.
#[tokio::test]
async fn work_unit_batch_interfaces_cover_empty_scoping_and_commit() {
    let db = in_memory_metadata_store().expect("in-memory store");
    let manager = CheckpointManager::new_for_project(1, db);
    let operation_id = "op-work-unit-batch";
    let stage = "embedding_generation";

    manager
        .create_checkpoint(CreateCheckpointParams {
            operation_id,
            operation_type: OperationKind::FullIndex,
            root_dir: "/project",
            total_files: 3,
            batch_size: 3,
            file_list_hash: "",
        })
        .await
        .expect("checkpoint created");

    // Empty input is a no-op on both interfaces.
    manager
        .insert_work_units(&[])
        .await
        .expect("empty batch insert must succeed");
    manager
        .update_work_unit_statuses(operation_id, stage, &[], WorkUnitStatus::Committed)
        .await
        .expect("empty batch status update must succeed");

    let records: Vec<WorkUnitCheckpointRecord> = (0..3)
        .map(|i| WorkUnitCheckpointRecord {
            id: None,
            project_id: 1,
            operation_id: operation_id.to_string(),
            stage: stage.to_string(),
            target_epoch: 1,
            work_unit_hash: format!("wu-{i}"),
            status: WorkUnitStatus::Running,
            item_count: 1,
            created_at: chrono::Utc::now().to_rfc3339(),
            updated_at: chrono::Utc::now().to_rfc3339(),
        })
        .collect();

    manager
        .insert_work_units(&records)
        .await
        .expect("batch insert");
    let listed = manager
        .get_work_units(operation_id, stage)
        .await
        .expect("list work units");
    assert_eq!(listed.len(), 3, "every staged record must be written");
    assert!(
        listed
            .iter()
            .all(|record| record.status == WorkUnitStatus::Running)
    );

    // A record scoped to another project is rejected before any row of
    // the batch is written, so a rejected batch leaves no partial state.
    let mut foreign = records[0].clone();
    foreign.project_id = 2;
    foreign.work_unit_hash = "wu-foreign".to_string();
    let rejected_batch = vec![records[0].clone(), foreign];
    let error = manager
        .insert_work_units(&rejected_batch)
        .await
        .expect_err("a foreign-project record must fail the whole batch");
    assert!(
        error.to_string().contains("project_id mismatch"),
        "unexpected error: {error}"
    );
    assert_eq!(
        manager
            .get_work_units(operation_id, stage)
            .await
            .expect("list work units")
            .len(),
        3,
        "a rejected batch must not write any row"
    );

    // The bulk status update flips every hash in one transaction.
    let hashes: Vec<String> = records
        .iter()
        .map(|record| record.work_unit_hash.clone())
        .collect();
    manager
        .update_work_unit_statuses(operation_id, stage, &hashes, WorkUnitStatus::Committed)
        .await
        .expect("batch status update");
    let listed = manager
        .get_work_units(operation_id, stage)
        .await
        .expect("list work units");
    assert_eq!(listed.len(), 3);
    assert!(
        listed
            .iter()
            .all(|record| record.status == WorkUnitStatus::Committed)
    );

    // A committed hash resolves through the point lookup.
    let committed = manager
        .get_work_unit_by_hash(operation_id, stage, &hashes[0])
        .await
        .expect("hash lookup")
        .expect("record exists");
    assert_eq!(committed.status, WorkUnitStatus::Committed);

    // Re-inserting an already-written hash violates the uniqueness
    // contract, so a resumed run must not double-write it.
    let mut replay = records[0].clone();
    replay.status = WorkUnitStatus::Running;
    assert!(
        manager.insert_work_units(&[replay]).await.is_err(),
        "duplicate work unit hash must be rejected"
    );
}
