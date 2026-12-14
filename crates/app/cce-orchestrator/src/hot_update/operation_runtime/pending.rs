//! Pending change queue and path helpers.

use super::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::Mutex;

use super::super::watch_change_queue::WatchChangeQueue;

impl HotUpdateOperationRuntime {
    pub async fn has_pending_changes(&self) -> bool {
        !self.pending_watch_changes.is_empty().await
    }

    pub async fn pending_changes_len(&self) -> usize {
        self.pending_watch_changes.len().await
    }

    pub fn pending_watch_changes(&self) -> Arc<WatchChangeQueue> {
        self.pending_watch_changes.clone()
    }

    /// Wire the shared config-change queue (owned by `ConfigReloadManager`).
    pub fn set_config_change_pending(&mut self, pending: Arc<Mutex<Vec<PathBuf>>>) {
        self.config_change_pending = pending;
    }

    /// Check if a configuration change is pending for the pipeline.
    pub async fn has_pending_config_changes(&self) -> bool {
        let pending = self.config_change_pending.lock().await;
        !pending.is_empty()
    }

    /// Take one pending configuration path for a `ConfigChange` operation.
    pub async fn take_one_config_change(&self) -> Option<PathBuf> {
        let mut pending = self.config_change_pending.lock().await;
        if pending.is_empty() {
            return None;
        }
        Some(pending.remove(0))
    }

    // ==================== Path helpers ====================

    /// Resolve a possibly project-relative path to its absolute on-disk
    /// location under the scan root.
    pub(crate) fn resolve_scan_path(&self, path: &Path) -> PathBuf {
        if path.is_absolute() {
            return path.to_path_buf();
        }
        let root = Path::new(&self.change_detector.scan_options().root_path);
        root.join(path)
    }

    /// Express a path relative to the scan root; absolute paths outside the
    /// root are returned unchanged (with a warning, as they break the
    /// project-relative path identity).
    ///
    /// Checkpoints already record the project-relative identity, so a
    /// relative input is only normalized. Relativizing it against the root
    /// would report it as "outside the scan root" on every resumed batch.
    pub(crate) fn relativize_scan_path(&self, path: &Path) -> PathBuf {
        if path.is_absolute() {
            let root = Path::new(&self.change_detector.scan_options().root_path);
            return PathBuf::from(cce_types::path::relativize(root, path));
        }
        PathBuf::from(cce_types::path::normalize_project_path(
            &path.to_string_lossy(),
        ))
    }

    // ==================== Change detection ====================
}
