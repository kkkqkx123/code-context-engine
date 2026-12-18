//! File indexer for deterministic file processing
//!
//! This module provides file indexing functionality with:
//! - Deterministic file sorting
//! - Batch splitting with clear boundaries
//! - Checkpoint-based recovery
//!
//! # Key Design Points
//!
//! 1. **Deterministic Sorting**: Files are sorted by path to ensure reproducible batching
//! 2. **File List Hashing**: Hash of sorted file list is computed for verification
//! 3. **Batch Boundary Tracking**: First and last file paths are recorded for validation

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::Arc;
use tracing::{debug, info};

use crate::CheckpointManager;
use crate::index::scan_file_store::ScanFileStore;
use cce_metrics::ScannerMetrics;
use cce_scanner::{FSScanner, FileEntry, RetainedBytes, ScanFailure, ScanOptions};
use cce_storage_common::metadb::{BatchCheckpointRecord, CheckpointRecord, CheckpointStatus};
use cce_types::{OperationKind, StorageError};

/// Error returned when recovery from an existing checkpoint is not possible
#[derive(Debug)]
pub struct RecoveryValidation {
    reason: String,
}

impl RecoveryValidation {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }

    pub fn reason(&self) -> &str {
        &self.reason
    }
}

/// File indexer for deterministic file processing with checkpoint support
#[derive(Clone)]
pub struct FileIndexer {
    /// Sorted file manifest (for reproducibility)
    store: Arc<ScanFileStore>,
    /// Hash of the sorted file list (for verification)
    file_list_hash: String,
    /// Checkpoint record
    checkpoint: CheckpointRecord,
    /// Paths the scanner skipped with an error (unreadable directories,
    /// files that failed to process). Surfaced in the index result so a
    /// subtree lost to permissions is not invisible.
    scan_failures: Vec<ScanFailure>,
    /// Bytes read during the scan, retained under the wave-aligned
    /// budget for ready-form consumption by the processing phase.
    /// Empty on recovery (no scan ran in this process).
    retained_bytes: Arc<RetainedBytes>,
}

impl FileIndexer {
    /// Initialize the file indexer
    ///
    /// This will:
    /// 1. Scan files from the root directory
    /// 2. Sort files deterministically by path
    /// 3. Compute file list hash for verification
    /// 4. Create and persist an initial checkpoint
    pub async fn initialize(
        root_dir: &Path,
        batch_size: usize,
        scan_options: &ScanOptions,
        checkpoint_manager: Option<Arc<CheckpointManager>>,
        scanner_metrics: Option<Arc<ScannerMetrics>>,
        plugin_registry: Option<Arc<cce_plugin::PluginRegistry>>,
    ) -> Result<Self, StorageError> {
        if batch_size == 0 {
            return Err(StorageError::query(
                "Scan batch size must be greater than zero",
            ));
        }
        let operation_id = format!("full_{}", chrono::Utc::now().timestamp_millis());
        let store = ScanFileStore::new(root_dir, &operation_id).map_err(StorageError::query)?;

        // 1. Scan files
        let mut scanner = FSScanner::new();
        if scan_options.retained_bytes_budget > 0 {
            scanner = scanner.with_retained_bytes_budget(scan_options.retained_bytes_budget);
        }
        if let Some(ref metrics) = scanner_metrics {
            scanner = scanner.with_scanner_metrics(metrics.clone());
        }
        if let Some(registry) = plugin_registry {
            scanner = scanner.with_plugin_registry(registry);
        }
        let mut write_error = None;
        let report = scanner
            .scan_streaming_report(scan_options, batch_size, |batch| {
                if write_error.is_none()
                    && let Err(error) = store.append_batch(batch)
                {
                    write_error = Some(error);
                }
            })
            .map_err(|e| StorageError::query(format!("Failed to scan files: {}", e)))?;
        if let Some(error) = write_error {
            return Err(StorageError::query(format!(
                "Failed to persist scan manifest: {error}"
            )));
        }
        let scan_failures = report.failures;
        let retained_bytes = scanner
            .retained_bytes()
            .unwrap_or_else(|| Arc::new(RetainedBytes::new(0)));

        info!(
            count = report.files_scanned,
            scan_failures = scan_failures.len(),
            root_dir = %root_dir.display(),
            "Scanned files, now sorting for deterministic processing"
        );

        // 2. Sort the on-disk manifest by path for deterministic batching.
        store.sort_by_path().map_err(StorageError::query)?;
        let total_files = store.count().map_err(StorageError::query)?;

        debug!(
            count = total_files,
            "Files sorted by path for deterministic batching"
        );

        // 3. Compute file list hash from the sorted manifest.
        let file_list_hash = Self::compute_file_list_hash_from_store(&store)?;

        // 4. Create and persist initial checkpoint (skip if no checkpoint_manager)

        let project_id = if let Some(ref cm) = checkpoint_manager {
            cm.create_checkpoint(crate::operation::checkpoint::CreateCheckpointParams {
                operation_id: &operation_id,
                operation_type: OperationKind::FullIndex,
                root_dir: &root_dir.to_string_lossy(),
                total_files: total_files as u32,
                batch_size: batch_size as u32,
                file_list_hash: &file_list_hash,
            })
            .await?;
            cm.project_id()
        } else {
            tracing::warn!("CheckpointManager not configured, skipping checkpoint persistence");
            0
        };

        let checkpoint = CheckpointRecord {
            id: None,
            project_id,
            operation_id,
            operation_type: OperationKind::FullIndex.to_string(),

            root_dir: root_dir.to_string_lossy().to_string(),
            total_files: total_files as u32,
            batch_size: batch_size as u32,

            current_batch_index: 0,
            current_phase: "Scanning".to_string(),

            file_list_hash: Some(file_list_hash.clone()),

            created_at: chrono::Utc::now().to_rfc3339(),
            updated_at: chrono::Utc::now().to_rfc3339(),
            last_error: None,
            failure_count: 0,

            status: CheckpointStatus::InProgress,
            active_flag: false,
            priority: 3,
            last_heartbeat: None,
            failed_at: None,
        };

        info!(
            operation_id = %checkpoint.operation_id,
            total_files = total_files,
            batch_size = batch_size,
            file_list_hash = %file_list_hash,
            "FileIndexer initialized"
        );

        Ok(Self {
            store,
            file_list_hash,
            checkpoint,
            scan_failures,
            retained_bytes,
        })
    }

    /// Compute the hash of the sorted file list (path + content hash)
    ///
    /// This hash is used to detect if the file list or file contents
    /// have changed between scans. Content hashes are included when
    /// available to detect content changes even when paths are the same.
    #[cfg(test)]
    fn compute_file_list_hash(files: &[FileEntry]) -> String {
        let mut hasher = DefaultHasher::new();
        for file in files {
            Self::hash_file(file, &mut hasher);
        }
        format!("{:x}", hasher.finish())
    }

    fn hash_file(file: &FileEntry, hasher: &mut DefaultHasher) {
        file.path.to_string_lossy().hash(hasher);
        file.content_hash.hash(hasher);
    }

    fn compute_file_list_hash_from_store(store: &ScanFileStore) -> Result<String, StorageError> {
        let mut hasher = DefaultHasher::new();
        store
            .for_each_file(|file| Self::hash_file(&file, &mut hasher))
            .map_err(StorageError::query)?;
        Ok(format!("{:x}", hasher.finish()))
    }

    /// Validate that a checkpoint is compatible with the current file state
    ///
    /// Checks:
    /// 1. File count is the same
    /// 2. Batch size is the same
    /// 3. Root directory is the same
    /// 4. File list hash matches (path + content hash fingerprint)
    /// 5. First and last files of the resume-start batch match the persisted
    ///    batch checkpoint boundary; when they do not (the file set changed
    ///    at that boundary), the previous completed batch's boundary is
    ///    re-validated as a fallback, since completed batches are
    ///    authoritative for the already-processed prefix.
    ///
    /// `batch_boundaries` must contain the persisted batch checkpoint records
    /// of the operation, at least for the resume-start batch and its
    /// predecessor. Records missing from the slice (batches never started)
    /// impose no constraint.
    pub fn validate_checkpoint(
        &self,
        checkpoint: &CheckpointRecord,
        batch_boundaries: &[BatchCheckpointRecord],
    ) -> Result<(), String> {
        // Check basic parameters
        if checkpoint.batch_size != self.checkpoint.batch_size {
            return Err(format!(
                "Batch size mismatch: {} vs {}",
                checkpoint.batch_size, self.checkpoint.batch_size
            ));
        }

        if checkpoint.root_dir != self.checkpoint.root_dir {
            return Err(format!(
                "Root directory mismatch: {} vs {}",
                checkpoint.root_dir, self.checkpoint.root_dir
            ));
        }

        // Check file count
        let current_files = self
            .store
            .count()
            .map_err(|error| format!("Failed to read scan manifest: {error}"))?;
        if checkpoint.total_files != current_files as u32 {
            return Err(format!(
                "File count changed: {} -> {}",
                checkpoint.total_files, current_files
            ));
        }

        // Check the persisted file list hash against the current scan.
        // A mismatch means the file set (paths and/or content hashes)
        // changed between the crash and the resume; the old batch boundaries
        // are no longer trustworthy and recovery must start over.
        if let Some(ref stored_hash) = checkpoint.file_list_hash
            && stored_hash != &self.file_list_hash
        {
            return Err(format!(
                "File list hash mismatch: checkpoint={stored_hash}, current={}",
                self.file_list_hash
            ));
        }

        // Check batch boundary files. The resume-start batch may carry a
        // stale boundary (it was being processed when the run died), so its
        // predecessor's boundary is validated as a fallback.
        let start_batch = checkpoint.current_batch_index;
        let mut boundary_failure: Option<String> = None;
        for probe in [start_batch, start_batch.saturating_sub(1)] {
            let Some(record) = batch_boundaries
                .iter()
                .find(|record| record.batch_index == probe)
            else {
                // No persisted boundary for this batch (never started or
                // never persisted): nothing stale to validate.
                continue;
            };
            match self.validate_batch_boundary(probe, record) {
                Ok(()) => {
                    boundary_failure = None;
                    break;
                }
                Err(error) => {
                    tracing::warn!(batch = probe, %error, "Batch boundary mismatch, probing previous batch");
                    boundary_failure = Some(error);
                }
            }
        }
        if let Some(error) = boundary_failure {
            return Err(error);
        }

        debug!(
            operation_id = %checkpoint.operation_id,
            "Checkpoint validation passed"
        );

        Ok(())
    }

    /// Validate the recorded first/last file boundary of a batch against the
    /// currently computed batch.
    pub fn validate_batch_boundary(
        &self,
        batch_index: u32,
        recorded: &BatchCheckpointRecord,
    ) -> Result<(), String> {
        let (current_first, current_last) = self
            .store
            .batch_boundary(batch_index as usize, self.checkpoint.batch_size as usize)?;
        if recorded.first_file != current_first || recorded.last_file != current_last {
            return Err(format!(
                "Batch {batch_index} boundary mismatch: recorded=[{}, {}], current=[{}, {}]",
                recorded.first_file, recorded.last_file, current_first, current_last
            ));
        }
        Ok(())
    }

    /// Load one batch from the on-disk manifest.
    ///
    /// Returns an error if batch_index is out of range.
    pub fn get_batch(&self, batch_index: usize) -> Result<Vec<FileEntry>, String> {
        self.store
            .get_batch(batch_index, self.checkpoint.batch_size as usize)
    }

    /// Get the total number of batches.
    ///
    /// Counting the manifest can fail; that failure is propagated instead of
    /// collapsing to an empty batch range, which would make a run look
    /// complete while nothing was processed.
    pub fn total_batches(&self) -> Result<usize, StorageError> {
        let batch_size = self.checkpoint.batch_size as usize;
        if batch_size == 0 {
            return Err(StorageError::query(
                "Scan batch size must be greater than zero",
            ));
        }
        self.store
            .count()
            .map(|count| count.div_ceil(batch_size))
            .map_err(StorageError::query)
    }

    /// Recover from an existing checkpoint
    ///
    /// This will:
    /// 1. Scan files from the root directory (same as initialize)
    /// 2. Sort files deterministically by path
    /// 3. Compute file list hash
    /// 4. Validate the existing checkpoint against current file state
    /// 5. If valid, return FileIndexer without creating a new DB entry
    ///
    /// Returns Err if the checkpoint is incompatible and a fresh start is needed.
    pub fn recover(
        root_dir: &Path,
        batch_size: usize,
        scan_options: &ScanOptions,
        existing_checkpoint: CheckpointRecord,
        scanner_metrics: Option<Arc<ScannerMetrics>>,
    ) -> Result<Self, RecoveryValidation> {
        if batch_size == 0 {
            return Err(RecoveryValidation::new(
                "Scan batch size must be greater than zero",
            ));
        }
        let store = ScanFileStore::new(root_dir, &existing_checkpoint.operation_id)
            .map_err(RecoveryValidation::new)?;

        // 1. Scan files
        let mut scanner = FSScanner::new();
        if scan_options.retained_bytes_budget > 0 {
            scanner = scanner.with_retained_bytes_budget(scan_options.retained_bytes_budget);
        }
        if let Some(ref metrics) = scanner_metrics {
            scanner = scanner.with_scanner_metrics(metrics.clone());
        }
        let mut write_error = None;
        let report = scanner
            .scan_streaming_report(scan_options, batch_size, |batch| {
                if write_error.is_none()
                    && let Err(error) = store.append_batch(batch)
                {
                    write_error = Some(error);
                }
            })
            .map_err(|e| RecoveryValidation::new(format!("Failed to scan files: {}", e)))?;
        if let Some(error) = write_error {
            return Err(RecoveryValidation::new(format!(
                "Failed to persist scan manifest: {error}"
            )));
        }
        let scan_failures = report.failures;
        let retained_bytes = scanner
            .retained_bytes()
            .unwrap_or_else(|| Arc::new(RetainedBytes::new(0)));

        // 2. Sort the manifest by path for deterministic batching.
        store.sort_by_path().map_err(RecoveryValidation::new)?;

        // 3. Compute file list hash from the sorted manifest.
        let file_list_hash = Self::compute_file_list_hash_from_store(&store)
            .map_err(|error| RecoveryValidation::new(error.to_string()))?;

        // 4. Validate existing checkpoint against current file state
        Self::validate_existing_checkpoint(
            &existing_checkpoint,
            store.count().map_err(RecoveryValidation::new)?,
            &file_list_hash,
            batch_size,
            root_dir,
        )?;

        info!(
            operation_id = %existing_checkpoint.operation_id,
            current_batch_index = existing_checkpoint.current_batch_index,
            total_files = existing_checkpoint.total_files,
            "Recovered from existing checkpoint"
        );

        Ok(Self {
            store,
            file_list_hash,
            checkpoint: existing_checkpoint,
            scan_failures,
            retained_bytes,
        })
    }

    /// Validate an existing checkpoint against current file state
    fn validate_existing_checkpoint(
        checkpoint: &CheckpointRecord,
        file_count: usize,
        file_list_hash: &str,
        batch_size: usize,
        root_dir: &Path,
    ) -> Result<(), RecoveryValidation> {
        if checkpoint.root_dir != root_dir.to_string_lossy() {
            return Err(RecoveryValidation::new(format!(
                "Root directory mismatch: checkpoint={}, current={}",
                checkpoint.root_dir,
                root_dir.display()
            )));
        }

        if checkpoint.batch_size as usize != batch_size {
            return Err(RecoveryValidation::new(format!(
                "Batch size mismatch: checkpoint={}, current={}",
                checkpoint.batch_size, batch_size
            )));
        }

        if checkpoint.total_files as usize != file_count {
            return Err(RecoveryValidation::new(format!(
                "File count changed: checkpoint={}, current={}",
                checkpoint.total_files, file_count
            )));
        }

        if let Some(ref hash) = checkpoint.file_list_hash
            && hash != file_list_hash
        {
            return Err(RecoveryValidation::new(
                "File list hash changed, file list differs from checkpoint",
            ));
        }

        Ok(())
    }

    /// Get the operation ID
    pub fn operation_id(&self) -> &str {
        &self.checkpoint.operation_id
    }

    /// Get the checkpoint record
    pub fn checkpoint(&self) -> &CheckpointRecord {
        &self.checkpoint
    }

    /// Number of scanned files in the manifest.
    ///
    /// Failures are propagated for the same reason as [`Self::total_batches`].
    pub fn file_count(&self) -> Result<usize, StorageError> {
        self.store.count().map_err(StorageError::query)
    }

    /// Visit files in deterministic batch order one at a time.
    pub fn for_each_file<F>(&self, visitor: F) -> Result<(), String>
    where
        F: FnMut(FileEntry),
    {
        self.store.for_each_file(visitor)
    }

    /// Visit batches in deterministic order, releasing each after the visit.
    pub fn for_each_batch<F>(&self, batch_size: usize, visitor: F) -> Result<(), String>
    where
        F: FnMut(Vec<FileEntry>),
    {
        self.store.for_each_batch(batch_size, visitor)
    }

    /// Get the file list hash
    pub fn file_list_hash(&self) -> &str {
        &self.file_list_hash
    }

    /// Paths the scanner skipped with an error during this run's scan.
    pub fn scan_failures(&self) -> &[ScanFailure] {
        &self.scan_failures
    }

    /// Bytes the scan read for fingerprinting, retained under the
    /// wave-aligned budget for the processing phase.
    pub fn retained_bytes(&self) -> &Arc<RetainedBytes> {
        &self.retained_bytes
    }
}

#[cfg(test)]
mod tests;
