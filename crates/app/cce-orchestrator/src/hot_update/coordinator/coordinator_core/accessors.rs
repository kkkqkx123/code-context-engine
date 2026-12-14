//! Coordinator accessors.

use super::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use cce_metrics::{HotUpdateMetrics, WatchMetrics};

use crate::hot_update::processors::UpdateProcessor;
use crate::hot_update::state::HotUpdateMode;
use crate::index::StorageCoordinator;
use crate::operation::{CheckpointManager, OperationCoordinator};

impl HotUpdateCoordinator {
    pub fn mode(&self) -> HotUpdateMode {
        self.mode
    }

    /// Get the configured watch root (None in periodic-scan mode or before
    /// `start_watch`).
    pub async fn watch_root(&self) -> Option<PathBuf> {
        self.operation
            .lock()
            .await
            .watch_root()
            .map(Path::to_path_buf)
    }

    /// Set watch root directly (used by startup durable replay when watch has not been started).
    pub async fn set_watch_root(&self, root: PathBuf) {
        self.operation.lock().await.set_watch_root(root);
    }

    /// Get total events processed
    pub fn total_events(&self) -> usize {
        self.total_events.load(Ordering::Relaxed)
    }

    /// Get the project ID
    pub async fn project_id(&self) -> i64 {
        self.operation.lock().await.project_id()
    }

    /// Set monitoring metrics
    pub fn with_metrics(mut self, metrics: Arc<HotUpdateMetrics>) -> Self {
        self.runtime_builder().set_metrics(metrics);
        self
    }

    /// Set watcher monitoring metrics
    pub fn with_watch_metrics(mut self, metrics: Arc<WatchMetrics>) -> Self {
        if let Some(ref mut watcher) = self.watch_coordinator {
            watcher.set_metrics(metrics.clone());
        }
        self.watch_metrics = Some(metrics);
        self
    }

    /// Set operation coordinator for hot-update queue management
    pub fn with_operation_coordinator(mut self, coordinator: Arc<OperationCoordinator>) -> Self {
        self.runtime_builder()
            .set_operation_coordinator(coordinator);
        self
    }

    /// Set stored processors for self-execution
    ///
    /// These processors are used by the background processor task
    /// and by run_with_stored_processors().
    pub fn with_processors(mut self, processors: Vec<Arc<dyn UpdateProcessor>>) -> Self {
        self.runtime_builder().set_stored_processors(processors);
        self
    }

    /// Set checkpoint manager for hot-update checkpoint persistence
    pub fn with_checkpoint_manager(mut self, manager: Arc<CheckpointManager>) -> Self {
        self.runtime_builder().set_checkpoint_manager(manager);
        self
    }

    /// Set the storage coordinator shared with the update processors.
    ///
    /// On resume the coordinator's candidate adoptability query decides
    /// whether persisted module progress markers stay valid.
    pub fn with_storage_coordinator(mut self, coordinator: Arc<StorageCoordinator>) -> Self {
        self.runtime_builder().set_storage_coordinator(coordinator);
        self
    }

    /// Attach a test-only parse counter shared with every file processor this
    /// coordinator creates. Production wiring never sets it.
    pub fn with_parse_probe(mut self, probe: Arc<AtomicUsize>) -> Self {
        self.runtime_builder().set_parse_probe(probe);
        self
    }

    pub fn with_heartbeat_interval(mut self, interval: std::time::Duration) -> Self {
        self.runtime_builder().set_heartbeat_interval(interval);
        self
    }

    /// Get the checkpoint manager, if configured.
    pub async fn checkpoint_manager(&self) -> Option<Arc<CheckpointManager>> {
        self.operation.lock().await.checkpoint_manager()
    }

    /// Get stored processors
    pub async fn stored_processors(&self) -> Vec<Arc<dyn UpdateProcessor>> {
        self.operation.lock().await.stored_processors().to_vec()
    }

    /// Check if there are pending file changes from watch events.
    ///
    /// Returns true if `pending_watch_changes` is non-empty, meaning
    /// there are accumulated events ready to be processed by a hot-update.
    pub async fn has_pending_changes(&self) -> bool {
        self.operation.lock().await.has_pending_changes().await
    }

    pub async fn pending_changes_len(&self) -> usize {
        self.operation.lock().await.pending_changes_len().await
    }

    /// Get a reference to the metrics (if enabled)
    pub async fn metrics(&self) -> Option<Arc<HotUpdateMetrics>> {
        self.operation.lock().await.metrics().cloned()
    }

    /// Check if storm is detected (delegated to ModeStateMachine)
    pub async fn is_storm(&self) -> bool {
        if let Some(ref state_machine) = self.mode_state_machine {
            let sm = state_machine.lock().await;
            sm.current_event_rate() > sm.config.storm_threshold
        } else {
            false
        }
    }
}
