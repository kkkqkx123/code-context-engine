use super::*;
use crate::index::vector_store::in_memory_metadata_store;
use cce_storage_common::MetadataStorage;
use cce_storage_common::metadb::{CheckpointRecord, CheckpointStatus};

fn make_checkpoint(
    operation_id: &str,
    updated_at: chrono::DateTime<chrono::Utc>,
    root_dir: &str,
) -> CheckpointRecord {
    CheckpointRecord {
        id: None,
        project_id: 1,
        operation_id: operation_id.to_string(),
        operation_type: OperationKind::FullIndex.to_string(),
        root_dir: root_dir.to_string(),
        total_files: 10,
        batch_size: 5,
        current_batch_index: 1,
        current_phase: "Parsing".to_string(),
        file_list_hash: Some("hash".to_string()),
        created_at: updated_at.to_rfc3339(),
        updated_at: updated_at.to_rfc3339(),
        last_error: None,
        failure_count: 0,
        status: CheckpointStatus::InProgress,
        active_flag: true,
        priority: 3,
        last_heartbeat: Some(updated_at.to_rfc3339()),
        failed_at: None,
    }
}

async fn insert_checkpoint(db: &MetadataStore, record: &CheckpointRecord) {
    db.checkpoint_create(record.project_id, record)
        .await
        .expect("Failed to insert checkpoint");
}

#[tokio::test]
async fn test_recover_unfinished_operations_filters_stale() {
    let db = in_memory_metadata_store().expect("Failed to create memory store");
    let coordinator = OperationCoordinator::new_for_project(1, db.clone())
        .expect("Failed to create coordinator")
        .with_recovery_freshness(3600);

    let now = chrono::Utc::now();
    insert_checkpoint(
        &db,
        &make_checkpoint(
            "fresh-op",
            now - chrono::Duration::seconds(60),
            "/project-a",
        ),
    )
    .await;
    insert_checkpoint(
        &db,
        &make_checkpoint(
            "stale-op",
            now - chrono::Duration::seconds(7200),
            "/project-b",
        ),
    )
    .await;

    let recovered = coordinator
        .recover_unfinished_operations()
        .await
        .expect("Failed to recover operations");
    assert_eq!(recovered, 1, "Only the fresh operation must be replayed");

    // The stale operation is marked Failed and must not be replayed.
    let stale = coordinator
        .checkpoint_manager()
        .get_checkpoint("stale-op")
        .await
        .expect("Failed to load stale checkpoint")
        .expect("Stale checkpoint must exist");
    assert_eq!(stale.status, CheckpointStatus::Failed);
    assert_eq!(stale.last_error.as_deref(), Some("stale recovery skipped"));
    assert!(!stale.active_flag, "Stale checkpoint must not stay active");

    // The fresh operation is enqueued.
    let (_active, pending) = coordinator
        .queue_stats()
        .await
        .expect("Failed to read queue stats");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].operation_id, "fresh-op");
}

#[tokio::test]
async fn test_recover_unfinished_operations_replays_all_without_window() {
    let db = in_memory_metadata_store().expect("Failed to create memory store");
    // No freshness window configured: legacy behavior replays everything.
    let coordinator =
        OperationCoordinator::new_for_project(1, db.clone()).expect("Failed to create coordinator");

    let now = chrono::Utc::now();
    insert_checkpoint(
        &db,
        &make_checkpoint(
            "fresh-op",
            now - chrono::Duration::seconds(60),
            "/project-a",
        ),
    )
    .await;
    insert_checkpoint(
        &db,
        &make_checkpoint("old-op", now - chrono::Duration::days(30), "/project-b"),
    )
    .await;

    let recovered = coordinator
        .recover_unfinished_operations()
        .await
        .expect("Failed to recover operations");
    assert_eq!(recovered, 2, "Without a window every operation is replayed");

    let (_active, pending) = coordinator
        .queue_stats()
        .await
        .expect("Failed to read queue stats");
    assert_eq!(pending.len(), 2);
}

#[tokio::test]
async fn test_recover_unfinished_operations_rejects_unparseable_timestamp() {
    let db = in_memory_metadata_store().expect("Failed to create memory store");
    let coordinator = OperationCoordinator::new_for_project(1, db.clone())
        .expect("Failed to create coordinator")
        .with_recovery_freshness(3600);

    let mut record = make_checkpoint("corrupt-op", chrono::Utc::now(), "/project-a");
    record.updated_at = "not-a-timestamp".to_string();
    insert_checkpoint(&db, &record).await;

    let recovered = coordinator
        .recover_unfinished_operations()
        .await
        .expect("Failed to recover operations");
    assert_eq!(recovered, 0);

    let checkpoint = coordinator
        .checkpoint_manager()
        .get_checkpoint("corrupt-op")
        .await
        .expect("Failed to load checkpoint")
        .expect("Checkpoint must exist");
    assert_eq!(checkpoint.status, CheckpointStatus::Failed);
}
