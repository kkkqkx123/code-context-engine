use super::*;
use crate::index::vector_store::in_memory_metadata_store;
use crate::operation::checkpoint::CreateCheckpointParams;

#[tokio::test]
async fn test_priority_ordering() {
    let db = in_memory_metadata_store().expect("Failed to create memory store");
    let queue = OperationQueue::new_for_project(1, db);

    // Enqueue in reverse priority order
    queue
        .enqueue(
            "hot1".to_string(),
            OperationKind::HotUpdate,
            "/path1".to_string(),
            OperationPriority::HotUpdate,
        )
        .await
        .expect("Failed to enqueue hot update");

    queue
        .enqueue(
            "full1".to_string(),
            OperationKind::FullIndex,
            "/path2".to_string(),
            OperationPriority::FullIndex,
        )
        .await
        .expect("Failed to enqueue full index");

    queue
        .enqueue(
            "inc1".to_string(),
            OperationKind::Incremental,
            "/path3".to_string(),
            OperationPriority::Incremental,
        )
        .await
        .expect("Failed to enqueue incremental");

    // Verify order when dequeuing
    let first = queue
        .dequeue()
        .await
        .expect("Failed to dequeue")
        .expect("Queue is empty");
    assert_eq!(first.operation_id, "full1");

    queue.complete_active().await.expect("Failed to complete");

    let second = queue
        .dequeue()
        .await
        .expect("Failed to dequeue")
        .expect("Queue is empty");
    assert_eq!(second.operation_id, "inc1");

    queue.complete_active().await.expect("Failed to complete");

    let third = queue
        .dequeue()
        .await
        .expect("Failed to dequeue")
        .expect("Queue is empty");
    assert_eq!(third.operation_id, "hot1");
}

/// A crashed run is reclaimed only once its heartbeat is stale: until then
/// a live operation keeps the active slot, after it the slot is free for
/// the next run.
#[tokio::test]
async fn test_cleanup_stale_operations_requires_a_stale_heartbeat() {
    let db = in_memory_metadata_store().expect("Failed to create memory store");
    let queue = OperationQueue::new_for_project(1, db.clone());

    // Production registers the operation checkpoint before it reaches the
    // queue; the active flag is an UPDATE on that row, so the row must
    // exist for the heartbeat path to be meaningful.
    crate::operation::CheckpointManager::new_for_project(1, db.clone())
        .create_checkpoint(CreateCheckpointParams {
            operation_id: "crashed",
            operation_type: OperationKind::HotUpdate,
            root_dir: "/path",
            total_files: 1,
            batch_size: 1,
            file_list_hash: "hash",
        })
        .await
        .expect("create operation checkpoint");

    queue
        .enqueue(
            "crashed".to_string(),
            OperationKind::HotUpdate,
            "/path".to_string(),
            OperationPriority::HotUpdate,
        )
        .await
        .expect("enqueue hot update");
    let active = queue
        .dequeue()
        .await
        .expect("dequeue")
        .expect("dequeued operation");
    assert_eq!(active.operation_id, "crashed");

    // A generous threshold must leave a freshly dequeued (heartbeating)
    // operation alone, and refreshing the heartbeat must keep doing so.
    assert_eq!(
        queue.cleanup_stale_operations(3600).await.expect("cleanup"),
        0,
        "a live operation must not be reclaimed"
    );
    queue.heartbeat("crashed").await.expect("heartbeat");
    assert_eq!(
        queue.cleanup_stale_operations(3600).await.expect("cleanup"),
        0,
        "a refreshed heartbeat still counts as live"
    );
    assert!(
        db.checkpoint_active(1)
            .await
            .expect("read active flag")
            .is_some(),
        "the active flag must survive a cleanup that found nothing stale"
    );

    // With nothing recent enough to survive, the slot is reclaimed so the
    // next run can start instead of waiting forever.
    assert_eq!(
        queue.cleanup_stale_operations(0).await.expect("cleanup"),
        1,
        "a stale active operation must be reclaimed"
    );
    assert!(
        db.checkpoint_active(1)
            .await
            .expect("read active flag")
            .is_none(),
        "the reclaimed operation must release the active flag"
    );

    // The queue is usable again: a new operation can be dequeued.
    queue
        .enqueue(
            "fresh".to_string(),
            OperationKind::HotUpdate,
            "/path".to_string(),
            OperationPriority::HotUpdate,
        )
        .await
        .expect("enqueue replacement");
    let replacement = queue
        .dequeue()
        .await
        .expect("dequeue")
        .expect("a reclaimed queue must hand out the next operation");
    assert_eq!(replacement.operation_id, "fresh");
}

#[tokio::test]
async fn test_deduplication() {
    let db = in_memory_metadata_store().expect("Failed to create memory store");
    let queue = OperationQueue::new_for_project(1, db);

    // Enqueue same operation twice
    queue
        .enqueue(
            "op1".to_string(),
            OperationKind::HotUpdate,
            "/path1".to_string(),
            OperationPriority::HotUpdate,
        )
        .await
        .expect("Failed to enqueue");

    queue
        .enqueue(
            "op2".to_string(),
            OperationKind::HotUpdate,
            "/path1".to_string(),
            OperationPriority::HotUpdate,
        )
        .await
        .expect("Failed to enqueue");

    let pending = queue.peek_pending().await.expect("Failed to peek");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].operation_id, "op2");
}

#[tokio::test]
async fn test_active_prevents_dequeue() {
    let db = in_memory_metadata_store().expect("Failed to create memory store");
    let queue = OperationQueue::new_for_project(1, db);

    queue
        .enqueue(
            "op1".to_string(),
            OperationKind::FullIndex,
            "/path1".to_string(),
            OperationPriority::FullIndex,
        )
        .await
        .expect("Failed to enqueue");

    queue
        .enqueue(
            "op2".to_string(),
            OperationKind::HotUpdate,
            "/path2".to_string(),
            OperationPriority::HotUpdate,
        )
        .await
        .expect("Failed to enqueue");

    // Dequeue first operation
    let first = queue
        .dequeue()
        .await
        .expect("Failed to dequeue")
        .expect("Queue is empty");
    assert_eq!(first.operation_id, "op1");

    // Try to dequeue while active - should return None
    let should_be_none = queue.dequeue().await.expect("Failed to dequeue");
    assert!(should_be_none.is_none());

    // Complete first and dequeue second
    queue.complete_active().await.expect("Failed to complete");
    let second = queue
        .dequeue()
        .await
        .expect("Failed to dequeue")
        .expect("Queue is empty");
    assert_eq!(second.operation_id, "op2");
}

/// The pending queue stays bounded; lowest-priority entries are
/// dropped when the queue exceeds its capacity.
#[tokio::test]
async fn test_pending_queue_bounded_drops_lowest_priority() {
    let db = in_memory_metadata_store().expect("Failed to create memory store");
    let queue = OperationQueue::new_for_project(1, db);

    // Distinct root dirs avoid deduplication across enqueues.
    for i in 0..(MAX_PENDING_OPERATIONS + 20) {
        queue
            .enqueue(
                format!("op-{i}"),
                OperationKind::HotUpdate,
                format!("/path-{i}"),
                OperationPriority::HotUpdate,
            )
            .await
            .expect("Failed to enqueue");
    }

    let pending = queue.peek_pending().await.expect("Failed to peek");
    assert_eq!(
        pending.len(),
        MAX_PENDING_OPERATIONS,
        "pending queue must stay bounded"
    );

    // The oldest (lowest-priority, pushed first) entries are the dropped
    // ones; the newest operations survive.
    assert!(
        pending
            .iter()
            .any(|op| op.operation_id == format!("op-{}", MAX_PENDING_OPERATIONS + 19)),
        "newest operations must survive the bound"
    );
    assert!(
        pending.iter().all(|op| op.operation_id != "op-0"),
        "oldest operations must be dropped"
    );
}

/// The DB persistence runs outside the queue locks, but the active
/// reservation is made atomically with the pop, so a second concurrent
/// dequeue observes the reserved slot and returns None instead of running
/// two operations at once.
#[tokio::test]
async fn test_dequeue_reservation_blocks_concurrent_dequeue() {
    let db = in_memory_metadata_store().expect("Failed to create memory store");
    let queue = Arc::new(OperationQueue::new_for_project(1, db));

    queue
        .enqueue(
            "op1".to_string(),
            OperationKind::FullIndex,
            "/path1".to_string(),
            OperationPriority::FullIndex,
        )
        .await
        .expect("Failed to enqueue");

    // Race two concurrent dequeues; exactly one must win.
    let q1 = queue.clone();
    let q2 = queue.clone();
    let (r1, r2) = tokio::join!(q1.dequeue(), q2.dequeue());
    let winners = r1.expect("first dequeue").map(|_| 1).unwrap_or(0)
        + r2.expect("second dequeue").map(|_| 1).unwrap_or(0);
    assert_eq!(
        winners, 1,
        "only one of two concurrent dequeues may claim the active slot"
    );

    // Complete the winner and dequeue the restored/lost operation only if
    // the active slot is free; the queue must not be stuck.
    queue
        .complete_active()
        .await
        .expect("Failed to complete active");
}
