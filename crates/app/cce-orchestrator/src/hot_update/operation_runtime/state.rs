//! Runtime state and heartbeat guard.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use tokio::sync::Mutex;

use std::time::Duration;

use crate::index::vector_store::MetadataStore;
use cce_metrics::HotUpdateMetrics;

use super::super::change_detector::ChangeDetector;
use super::super::processors::UpdateProcessor;
use super::super::watch_change_queue::WatchChangeQueue;

pub struct HotUpdateOperationRuntime {
    /// Project ID: 0 for global project, >0 for user projects
    pub(crate) project_id: i64,
    /// Change detector for scan-based change detection.
    pub(crate) change_detector: ChangeDetector,
    /// Metadata store for reading the previously indexed state.
    pub(crate) metadata_store: Option<MetadataStore>,
    /// Checkpoint manager for hot-update checkpoint persistence.
    pub(crate) checkpoint_manager: Option<Arc<crate::operation::CheckpointManager>>,
    /// Storage coordinator shared with the update processors.
    pub(crate) storage_coordinator: Option<Arc<crate::index::StorageCoordinator>>,
    /// Operation coordinator for the hot-update queue.
    pub(crate) operation_coordinator: Option<Arc<crate::operation::OperationCoordinator>>,
    /// Watch root path.
    pub(crate) watch_root: Option<PathBuf>,
    /// Test-only parse counter shared with every `FileProcessor`.
    pub(crate) parse_probe: Option<Arc<AtomicUsize>>,
    /// Pending file changes accumulated from file watch events (bounded with
    /// overflow backpressure).
    pub(crate) pending_watch_changes: Arc<WatchChangeQueue>,
    /// Pending configuration-change paths queued for the operation pipeline.
    ///
    /// The coordinator wires the shared queue owned by `ConfigReloadManager`
    /// so `handle_config_change` enqueues directly into it; `run_operation`
    /// drains one path per `ConfigChange` operation.
    pub(crate) config_change_pending: Arc<Mutex<Vec<PathBuf>>>,
    /// Processors stored for self-execution without an external caller.
    pub(crate) stored_processors: Vec<Arc<dyn UpdateProcessor>>,
    /// Monitoring metrics (optional).
    pub(crate) metrics: Option<Arc<HotUpdateMetrics>>,
    /// License header filtering configuration applied to file processors
    /// created for this project's operations.
    pub(crate) license_header: cce_config::LicenseHeaderConfig,
    /// Heartbeat interval for long-running operations.
    ///
    /// The runtime periodically refreshes `checkpoint.last_heartbeat` while an
    /// operation is in flight so `cleanup_stale_active` does not clear a live
    /// operation. Defaults to 60s; may be overridden from
    /// `orchestrator.heartbeat_interval_secs`.
    pub(crate) heartbeat_interval: Duration,
    /// Anonymous-RSS ceiling in KiB arming the wave-gap governor for hot
    /// update parsing; mirrors `orchestrator.batch.rss_ceiling_kb`.
    pub(crate) rss_ceiling_kb: u64,
    /// Anonymous-RSS threshold in KiB arming conditional allocator
    /// reclamation between hot-update waves.
    pub(crate) arena_trim_rss_threshold_kb: u64,
}

/// Guard that aborts the periodic heartbeat task on drop.
///
/// The task is spawned when an operation becomes active and is cancelled once
/// the operation reaches a terminal state (`commit`/`abort`). The abort is
/// best-effort: the spawned task handles its own errors with a warn log.
pub(crate) struct HeartbeatGuard {
    pub(crate) handle: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for HeartbeatGuard {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
    }
}
