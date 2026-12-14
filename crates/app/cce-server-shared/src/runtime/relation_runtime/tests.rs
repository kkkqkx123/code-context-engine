use super::*;
use cce_codegraph::index::RelationIndex;

#[tokio::test]
async fn test_runtime_state_transitions() {
    let runtime = RelationRuntime::new(1);

    // Initial state
    assert_eq!(runtime.get_state().await, RelationRuntimeState::Unloaded);

    // Set loading
    runtime.set_loading().await;
    assert_eq!(runtime.get_state().await, RelationRuntimeState::Loading);

    // Publish snapshot
    let index = RelationIndex::new();
    let snap_index = Arc::new(RelationSnapshotIndex::from_index(&index));
    runtime
        .publish_snapshot(snap_index, 1, SnapshotIntegrity::Full, None)
        .await;
    assert_eq!(runtime.get_state().await, RelationRuntimeState::Available);

    // Set updating
    runtime.set_updating().await;
    assert_eq!(runtime.get_state().await, RelationRuntimeState::Updating);

    // Report failure
    runtime.report_failure("test error".to_string()).await;
    assert_eq!(runtime.get_state().await, RelationRuntimeState::Degraded);

    // Clear
    runtime.clear().await;
    assert_eq!(runtime.get_state().await, RelationRuntimeState::Unloaded);
}

#[tokio::test]
async fn test_snapshot_publishing() {
    let runtime = RelationRuntime::new(1);

    let index = RelationIndex::new();
    let snap_index = Arc::new(RelationSnapshotIndex::from_index(&index));
    runtime
        .publish_snapshot(
            snap_index.clone(),
            1,
            SnapshotIntegrity::Full,
            Some("manifest-1".to_string()),
        )
        .await;

    let snapshot = runtime.get_snapshot().await;
    assert!(snapshot.is_some());
    let snapshot = snapshot.unwrap();
    assert_eq!(snapshot.project_id, 1);
    assert_eq!(snapshot.relation_epoch, 1);
    assert_eq!(snapshot.integrity, SnapshotIntegrity::Full);
    assert_eq!(snapshot.manifest_id, Some("manifest-1".to_string()));
}

#[tokio::test]
async fn test_capability_info() {
    let runtime = RelationRuntime::new(1);

    // Initially unavailable
    let info = runtime.get_capability_info().await;
    assert!(info.enabled);
    assert!(!info.available);

    // After publishing
    let index = RelationIndex::new();
    let snap_index = Arc::new(RelationSnapshotIndex::from_index(&index));
    runtime
        .publish_snapshot(snap_index, 1, SnapshotIntegrity::Full, None)
        .await;

    let info = runtime.get_capability_info().await;
    assert!(info.enabled);
    assert!(info.available);
    assert_eq!(info.relation_epoch, 1);
}

#[tokio::test]
async fn failure_emits_explicit_relation_events() {
    let runtime = RelationRuntime::new(1);
    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let captured = Arc::clone(&events);
    runtime
        .subscribe(RelationRuntimeListener::new(move |event| {
            captured.lock().unwrap().push(event.clone());
        }))
        .await;

    // Set updating emits a Stale event.
    runtime.set_updating().await;
    // Failure emits PublishFailed; with a served snapshot it also emits Stale.
    let index = RelationIndex::new();
    let snap_index = Arc::new(RelationSnapshotIndex::from_index(&index));
    runtime
        .publish_snapshot(snap_index, 1, SnapshotIntegrity::Full, None)
        .await;
    runtime
        .report_failure("delta validation failed".to_string())
        .await;

    let events = events.lock().unwrap().clone();
    let publish_failed: Vec<_> = events
        .iter()
        .filter(|e| matches!(e, RelationRuntimeEvent::PublishFailed { .. }))
        .collect();
    let stale: Vec<_> = events
        .iter()
        .filter(|e| matches!(e, RelationRuntimeEvent::Stale { .. }))
        .collect();
    assert_eq!(publish_failed.len(), 1, "failure must emit PublishFailed");
    assert_eq!(
        stale.len(),
        2,
        "updating + degraded-with-snapshot must emit Stale"
    );
    if let RelationRuntimeEvent::PublishFailed { project_id, error } = &publish_failed[0] {
        assert_eq!(*project_id, 1);
        assert!(error.contains("delta validation failed"));
    }
}

#[tokio::test]
async fn rebuild_failure_settles_updating_and_keeps_serving() {
    let runtime = RelationRuntime::new(1);
    let index = RelationIndex::new();
    runtime
        .publish_snapshot(
            Arc::new(RelationSnapshotIndex::from_index(&index)),
            4,
            SnapshotIntegrity::Full,
            None,
        )
        .await;
    runtime.set_updating().await;

    runtime
        .report_rebuild_failure("rebuild aborted".to_string())
        .await;

    assert_eq!(runtime.get_state().await, RelationRuntimeState::Degraded);
    let info = runtime.get_capability_info().await;
    assert!(!info.relation_rebuilding);
    assert!(info.available, "the previous generation keeps serving");
    assert_eq!(info.relation_epoch, 4);
    assert_eq!(runtime.get_metadata().await.failure_count, 1);
}

#[tokio::test]
async fn rebuild_failure_is_inert_outside_the_updating_state() {
    let runtime = RelationRuntime::new(1);
    runtime
        .publish_snapshot(
            Arc::new(RelationSnapshotIndex::from_index(&RelationIndex::new())),
            2,
            SnapshotIntegrity::Full,
            None,
        )
        .await;

    runtime
        .report_rebuild_failure("stale notification".to_string())
        .await;

    assert_eq!(runtime.get_state().await, RelationRuntimeState::Available);
    assert_eq!(runtime.get_metadata().await.failure_count, 0);
    assert!(runtime.get_capability_info().await.available);
}
