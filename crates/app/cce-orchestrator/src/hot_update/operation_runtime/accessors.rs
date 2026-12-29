//! Runtime accessors and heartbeat.

use super::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use tokio::sync::Mutex;

use std::time::Duration;

use crate::index::vector_store::MetadataStore;
use cce_metrics::HotUpdateMetrics;

use super::super::change_detector::ChangeDetector;
use super::super::processors::UpdateProcessor;
use super::super::watch_change_queue::WatchChangeQueue;

impl HotUpdateOperationRuntime {
    /// Create the runtime for a project.
    pub fn new(
        project_id: i64,
        store: MetadataStore,
        scan_options: cce_scanner::ScanOptions,
    ) -> Self {
        let mut change_detector = ChangeDetector::new(store, scan_options);
        change_detector.set_project_id(project_id);
        let batch_defaults = cce_config::BatchConfig::default();
        Self {
            project_id,
            change_detector,
            metadata_store: None,
            checkpoint_manager: None,
            storage_coordinator: None,
            operation_coordinator: None,
            watch_root: None,
            parse_probe: None,
            pending_watch_changes: Arc::new(WatchChangeQueue::with_default_capacity()),
            config_change_pending: Arc::new(Mutex::new(Vec::new())),
            stored_processors: Vec::new(),
            metrics: None,
            license_header: cce_config::LicenseHeaderConfig::default(),
            heartbeat_interval: Duration::from_secs(60),
            rss_ceiling_kb: batch_defaults.rss_ceiling_kb,
            arena_trim_rss_threshold_kb: batch_defaults.arena_trim_rss_threshold_kb,
        }
    }

    // ==================== Accessors (for the coordinator) ====================

    pub fn project_id(&self) -> i64 {
        self.project_id
    }

    pub fn watch_root(&self) -> Option<&Path> {
        self.watch_root.as_deref()
    }

    pub fn set_watch_root(&mut self, root: PathBuf) {
        self.watch_root = Some(root);
    }

    /// Test-only: drop the watch root so ownership checks reject everything.
    #[cfg(test)]
    pub fn clear_watch_root(&mut self) {
        self.watch_root = None;
    }

    pub fn change_detector_mut(&mut self) -> &mut ChangeDetector {
        &mut self.change_detector
    }

    pub fn metadata_store(&self) -> Option<&MetadataStore> {
        self.metadata_store.as_ref()
    }

    pub fn set_metadata_store(&mut self, store: MetadataStore) {
        self.metadata_store = Some(store.clone());
        self.change_detector =
            ChangeDetector::new(store, self.change_detector.scan_options().clone());
        self.change_detector.set_project_id(self.project_id);
    }

    pub fn set_storage_coordinator(&mut self, coordinator: Arc<crate::index::StorageCoordinator>) {
        self.storage_coordinator = Some(coordinator);
    }

    pub fn set_operation_coordinator(
        &mut self,
        coordinator: Arc<crate::operation::OperationCoordinator>,
    ) {
        self.operation_coordinator = Some(coordinator);
    }

    pub fn set_checkpoint_manager(&mut self, manager: Arc<crate::operation::CheckpointManager>) {
        self.checkpoint_manager = Some(manager);
    }

    pub fn checkpoint_manager(&self) -> Option<Arc<crate::operation::CheckpointManager>> {
        self.checkpoint_manager.clone()
    }

    pub fn set_stored_processors(&mut self, processors: Vec<Arc<dyn UpdateProcessor>>) {
        self.stored_processors = processors;
    }

    pub fn stored_processors(&self) -> &[Arc<dyn UpdateProcessor>] {
        &self.stored_processors
    }

    pub fn set_parse_probe(&mut self, probe: Arc<AtomicUsize>) {
        self.parse_probe = Some(probe);
    }

    pub fn set_metrics(&mut self, metrics: Arc<HotUpdateMetrics>) {
        self.metrics = Some(metrics);
    }

    pub fn set_license_config(&mut self, config: cce_config::LicenseHeaderConfig) {
        self.license_header = config;
    }

    /// Apply the effective anonymous-RSS thresholds used by hot-update
    /// wave-gap reclamation and governor decisions.
    pub fn set_rss_thresholds(&mut self, rss_ceiling_kb: u64, arena_trim_rss_threshold_kb: u64) {
        self.rss_ceiling_kb = rss_ceiling_kb;
        self.arena_trim_rss_threshold_kb = arena_trim_rss_threshold_kb;
    }

    pub fn metrics(&self) -> Option<&Arc<HotUpdateMetrics>> {
        self.metrics.as_ref()
    }

    pub fn set_heartbeat_interval(&mut self, interval: Duration) {
        self.heartbeat_interval = interval;
    }

    #[allow(dead_code)]
    pub fn heartbeat_interval(&self) -> Duration {
        self.heartbeat_interval
    }

    pub(crate) fn spawn_heartbeat_guard(&self, operation_id: &str) -> Option<HeartbeatGuard> {
        let coordinator = self.operation_coordinator.clone()?;
        let op_id = operation_id.to_string();
        let interval = self.heartbeat_interval;
        let handle = tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            ticker.tick().await;
            loop {
                ticker.tick().await;
                if let Err(error) = coordinator.heartbeat(&op_id).await {
                    tracing::warn!(
                        operation_id = %op_id,
                        error = %error,
                        "Periodic heartbeat failed"
                    );
                } else {
                    tracing::trace!(operation_id = %op_id, "Heartbeat refreshed");
                }
            }
        });
        Some(HeartbeatGuard {
            handle: Some(handle),
        })
    }
}
