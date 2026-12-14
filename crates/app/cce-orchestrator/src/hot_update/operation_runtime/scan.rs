//! Change detection and scanning.

use super::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::super::change_detector::CacheUpdateResult;
use super::super::error::Result;
use super::super::processors::UpdateProcessor;
use crate::operation::{OperationContext, OperationResult, OperationType};

impl HotUpdateOperationRuntime {
    pub async fn initialize_cache(&mut self, project_root: &Path) -> Result<usize> {
        self.change_detector
            .set_root_path(&project_root.to_string_lossy());
        self.change_detector.initialize().await
    }

    /// Set the scan root path without priming the change-detection cache.
    pub fn set_scan_root_path(&mut self, project_root: &Path) {
        self.change_detector
            .set_root_path(&project_root.to_string_lossy());
    }

    /// Replace the scan universe selecting the indexed file set.
    ///
    /// The detector clears its incremental reuse state, so callers syncing
    /// an unchanged universe should compare first and skip the call.
    pub fn set_scan_options(&mut self, scan_options: cce_scanner::ScanOptions) {
        self.change_detector.set_scan_options(scan_options);
    }

    /// Current scan universe of the change detector.
    pub fn scan_options(&self) -> cce_scanner::ScanOptions {
        self.change_detector.scan_options().clone()
    }

    /// Check if there are file changes (without updating).
    pub async fn check_changes(&self) -> bool {
        self.change_detector.check_changes().await
    }

    /// Scan files and detect changes
    pub(crate) async fn scan_and_detect_changes(&self) -> Result<CacheUpdateResult> {
        self.change_detector.scan_and_detect().await
    }

    /// Get change-detection statistics for monitoring.
    pub async fn change_detection_stats(&self) -> Result<super::super::ChangeDetectionStats> {
        let stored_files = self.change_detector.count_stored_files().await?;
        Ok(super::super::ChangeDetectionStats { stored_files })
    }

    // ==================== Operation lifecycle ====================

    pub async fn begin_operation(&self, operation_type: OperationType) -> Result<OperationContext> {
        let operation_id = uuid::Uuid::new_v4().to_string();
        let file_count = 1000; // Default estimate
        Ok(OperationContext::new(
            self.project_id,
            operation_id,
            operation_type,
            file_count,
        ))
    }

    /// Run an explicitly supplied HTTP/watch change set through the same
    /// candidate publication pipeline as filesystem events.
    pub async fn run_explicit_changes(
        &self,
        changes: Vec<(PathBuf, bool)>,
    ) -> Result<OperationResult> {
        self.pending_watch_changes.extend(changes).await;
        let mut ctx = self.begin_operation(OperationType::HotUpdate).await?;
        self.run_with_stored_processors(&mut ctx).await
    }

    /// Run operation using stored processors
    pub async fn run_with_stored_processors(
        &self,
        ctx: &mut OperationContext,
    ) -> Result<OperationResult> {
        let processor_refs: Vec<Arc<dyn UpdateProcessor>> = self.stored_processors.clone();
        let refs: Vec<&dyn UpdateProcessor> = processor_refs.iter().map(|p| p.as_ref()).collect();
        self.run_operation(ctx, &refs).await
    }
}
