//! Checkpoint manager for unified checkpoint operations
//!
//! This module provides a high-level API for managing checkpoints:
//! - Creating and updating checkpoints
//! - Recording file-level progress
//! - Querying checkpoint states
//! - Recovery support

use crate::index::vector_store::MetadataStore;
use cce_storage_common::MetadataStorage;
use cce_storage_common::metadb::{
    BatchCheckpointRecord, CheckpointRecord, CheckpointStatus, FileCheckpointRecord,
    WorkUnitCheckpointRecord, WorkUnitStatus, validate_checkpoint,
};
use cce_types::{OperationKind, StorageError};
use chrono::Utc;
use std::sync::Arc;
use tracing::{debug, info, trace};

use super::file_diff::FileDiffManager;

mod payload;

pub(crate) use payload::plugin_fingerprint_for;
pub use payload::{
    PARSED_CHECKPOINT_SCHEMA_VERSION, ParsedCheckpointEnvelope, ParsedCheckpointPayload,
    SUMMARY_CHECKPOINT_SCHEMA_VERSION, SummaryCheckpointPayload, decode_parsed_checkpoint,
    decode_summary_checkpoint, encode_parsed_checkpoint, encode_summary_checkpoint,
    persist_summaries_to_checkpoints,
};

/// Checkpoint manager for CRUD operations
///
/// This manager provides a facade for checkpoint operations, delegating
/// file difference tracking
/// to FileDiffManager while keeping core checkpoint operations here.
pub struct CheckpointManager {
    /// Encoded parsed-checkpoint payload bytes saved this process.
    /// Compared against relation-spool bytes it prices the
    /// checkpoint/spool double-write.
    encoded_bytes: std::sync::atomic::AtomicU64,
    /// Project ID for multi-project support: 0 for global project, >0 for user projects
    project_id: i64,
    /// Relation backend for checkpoint persistence
    db: MetadataStore,
    /// Manager for file difference tracking
    file_diff_manager: Arc<FileDiffManager>,
}

/// Parameters for creating a new checkpoint
pub struct CreateCheckpointParams<'a> {
    pub operation_id: &'a str,
    pub operation_type: OperationKind,
    pub root_dir: &'a str,
    pub total_files: u32,
    pub batch_size: u32,
    pub file_list_hash: &'a str,
}

impl CheckpointManager {
    /// Create a checkpoint manager for a specific project (project_id must be > 0)
    pub fn new_for_project(project_id: i64, db: MetadataStore) -> Self {
        assert!(
            project_id > 0,
            "project_id must be > 0 for explicit project"
        );
        let file_diff_manager = Arc::new(FileDiffManager::new(project_id, db.clone()));

        Self {
            encoded_bytes: std::sync::atomic::AtomicU64::new(0),
            project_id,
            db,
            file_diff_manager,
        }
    }

    /// Get file diff manager for direct access
    pub fn file_diff_manager(&self) -> Arc<FileDiffManager> {
        self.file_diff_manager.clone()
    }

    /// Get project ID (0 for global project, >0 for user projects)
    pub fn project_id(&self) -> i64 {
        self.project_id
    }

    /// Return the shared relation backend used by checkpoints.
    ///
    /// File-level progress uses the same durable store so a recovered
    /// operation cannot observe a different state projection from its
    /// operation checkpoint.
    pub fn database(&self) -> MetadataStore {
        self.db.clone()
    }

    /// Create a new operation checkpoint
    pub async fn create_checkpoint(
        &self,
        params: CreateCheckpointParams<'_>,
    ) -> Result<CheckpointRecord, StorageError> {
        let priority = match params.operation_type {
            OperationKind::FullIndex => 3,
            OperationKind::Incremental => 2,
            OperationKind::HotUpdate => 1,
            OperationKind::ConfigChange => 1,
        };
        let now = chrono::Utc::now().to_rfc3339();
        let checkpoint = CheckpointRecord {
            id: None,
            project_id: self.project_id,
            operation_id: params.operation_id.to_string(),
            operation_type: params.operation_type.to_string(),
            root_dir: params.root_dir.to_string(),
            total_files: params.total_files,
            batch_size: params.batch_size,
            current_batch_index: 0,
            current_phase: "Scanning".to_string(),
            file_list_hash: Some(params.file_list_hash.to_string()),
            created_at: now.clone(),
            updated_at: now.clone(),
            last_error: None,
            failure_count: 0,
            status: CheckpointStatus::InProgress,
            active_flag: false,
            priority,
            last_heartbeat: Some(now),
            failed_at: None,
        };

        self.db
            .checkpoint_create(self.project_id, &checkpoint)
            .await?;

        trace!(
            operation_id = %params.operation_id,
            total_files = params.total_files,
            batch_size = params.batch_size,
            "Checkpoint created and persisted"
        );

        Ok(checkpoint)
    }

    /// Create a batch checkpoint
    pub async fn create_batch_checkpoint(
        &self,
        operation_id: &str,
        batch_index: u32,
        first_file: &str,
        last_file: &str,
        file_count: u32,
    ) -> Result<BatchCheckpointRecord, StorageError> {
        let batch = BatchCheckpointRecord {
            id: None,
            operation_id: operation_id.to_string(),
            batch_index,
            first_file: first_file.to_string(),
            last_file: last_file.to_string(),
            file_count,
            processed_files: 0,
            failed_files: 0,
            entities_extracted: 0,
            relations_found: 0,
            chunks_generated: 0,
            vectors_stored: 0,
            start_time: chrono::Utc::now().to_rfc3339(),
            end_time: None,
            duration_ms: None,
            created_at: chrono::Utc::now().to_rfc3339(),
            updated_at: chrono::Utc::now().to_rfc3339(),
        };

        self.db
            .checkpoint_batch_create(self.project_id, &batch)
            .await?;

        trace!(
            operation_id = %operation_id,
            batch_index = batch_index,
            "Batch checkpoint created and persisted"
        );

        Ok(batch)
    }

    /// Create a file checkpoint
    pub async fn create_file_checkpoint(
        &self,
        operation_id: &str,
        batch_index: u32,
        file_path: &str,
    ) -> Result<FileCheckpointRecord, StorageError> {
        let file = FileCheckpointRecord {
            id: None,
            operation_id: operation_id.to_string(),
            batch_index,
            file_path: file_path.to_string(),
            file_id: None,
            language: None,
            file_size: None,
            content_hash: None,
            parsed_data: None,
            parse_error: None,
            summary_data: None,
            embedding_count: 0,
            bm25_doc_id: None,
            export_path: None,
            render_fingerprint: None,
            module_progress: None,
            created_at: chrono::Utc::now().to_rfc3339(),
            updated_at: chrono::Utc::now().to_rfc3339(),
        };

        trace!(
            operation_id = %operation_id,
            file_path = file_path,
            "File checkpoint created"
        );

        Ok(file)
    }

    /// Save a file checkpoint to the database
    ///
    /// This is called after processing each file through the pipeline.
    /// It persists parsed data artifacts.
    /// Encoded parsed-checkpoint bytes saved through this manager.
    pub fn encoded_checkpoint_bytes(&self) -> u64 {
        self.encoded_bytes
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    pub async fn save_file_checkpoint(
        &self,
        file_checkpoint: &FileCheckpointRecord,
    ) -> Result<(), StorageError> {
        if let Some(parsed_data) = &file_checkpoint.parsed_data {
            self.encoded_bytes.fetch_add(
                parsed_data.len() as u64,
                std::sync::atomic::Ordering::Relaxed,
            );
        }
        trace!(
            file_path = %file_checkpoint.file_path,
            "Saving file checkpoint"
        );

        self.db
            .file_checkpoint_upsert(self.project_id, file_checkpoint)
            .await?;

        trace!(
            file_path = %file_checkpoint.file_path,
            "File checkpoint saved successfully"
        );

        Ok(())
    }

    /// Get a single file checkpoint by operation ID and file path.
    pub async fn get_file_checkpoint(
        &self,
        operation_id: &str,
        file_path: &str,
    ) -> Result<Option<FileCheckpointRecord>, StorageError> {
        self.db
            .file_checkpoint_get(self.project_id, operation_id, file_path)
            .await
    }

    /// Get a checkpoint by operation ID
    pub async fn get_checkpoint(
        &self,
        operation_id: &str,
    ) -> Result<Option<CheckpointRecord>, StorageError> {
        trace!(
            operation_id = %operation_id,
            "Retrieving checkpoint"
        );

        self.db.checkpoint_get(self.project_id, operation_id).await
    }

    /// Get all files in a batch
    pub async fn get_batch_files(
        &self,
        operation_id: &str,
        batch_index: u32,
    ) -> Result<Vec<FileCheckpointRecord>, StorageError> {
        trace!(
            operation_id = %operation_id,
            batch_index = batch_index,
            "Retrieving batch files"
        );

        self.db
            .checkpoint_batch_files(self.project_id, operation_id, batch_index)
            .await
    }

    /// Get the batch checkpoint record of a specific batch.
    ///
    /// The record carries the `first_file` / `last_file` boundary that the
    /// batch was processed against; recovery compares them with the current
    /// deterministic batching to detect boundary drift.
    pub async fn get_batch_checkpoint(
        &self,
        operation_id: &str,
        batch_index: u32,
    ) -> Result<Option<BatchCheckpointRecord>, StorageError> {
        self.db
            .checkpoint_batch_get(self.project_id, operation_id, batch_index)
            .await
    }

    /// Get failed files in an operation
    pub async fn get_failed_files(
        &self,
        operation_id: &str,
    ) -> Result<Vec<(String, String)>, StorageError> {
        trace!(
            operation_id = %operation_id,
            "Retrieving failed files"
        );

        self.db
            .checkpoint_failed_files(self.project_id, operation_id)
            .await
    }

    /// Update checkpoint status
    pub async fn update_checkpoint_status(
        &self,
        operation_id: &str,
        status: CheckpointStatus,
    ) -> Result<(), StorageError> {
        trace!(
            operation_id = %operation_id,
            status = %status,
            "Updating checkpoint status"
        );

        self.db
            .checkpoint_set_status(self.project_id, operation_id, status)
            .await
    }

    /// Update current batch index
    pub async fn update_current_batch_index(
        &self,
        operation_id: &str,
        batch_index: u32,
    ) -> Result<(), StorageError> {
        trace!(
            operation_id = %operation_id,
            batch_index = batch_index,
            "Updating current batch index"
        );

        self.db
            .checkpoint_set_batch_index(self.project_id, operation_id, batch_index)
            .await
    }

    /// Validate and recover from checkpoint
    ///
    /// Only a checkpoint whose operation type and root directory match the
    /// caller's are considered: a hot-update recovery must never adopt the
    /// unfinished checkpoint of a full-index (or of another watched root).
    pub async fn validate_and_recover_checkpoint(
        &self,
        operation_id: &str,
        operation_type: OperationKind,
        root_dir: &str,
    ) -> Result<Option<CheckpointRecord>, StorageError> {
        let checkpoint = self
            .db
            .checkpoint_latest_incomplete(self.project_id, operation_type.as_str(), root_dir)
            .await?;

        if let Some(checkpoint) = checkpoint {
            validate_checkpoint(&checkpoint)?;
            info!(
                requested_operation_id = %operation_id,
                recovered_operation_id = %checkpoint.operation_id,
                operation_type = %operation_type,
                root_dir = %root_dir,
                "Checkpoint validation passed"
            );
            return Ok(Some(checkpoint));
        }

        Ok(None)
    }

    /// Mark an operation checkpoint as completed
    ///
    /// Updates the checkpoint status to Completed in the database.
    /// This prevents the operation from being re-recovered on process restart.
    pub async fn mark_operation_completed(&self, operation_id: &str) -> Result<(), StorageError> {
        trace!(
            operation_id = %operation_id,
            "Marking operation checkpoint as completed"
        );

        // Get current checkpoint
        let checkpoint = self
            .db
            .checkpoint_get(self.project_id, operation_id)
            .await?;

        if let Some(mut cp) = checkpoint {
            cp.status = CheckpointStatus::Completed;
            cp.updated_at = Utc::now().to_rfc3339();

            self.db.checkpoint_update(self.project_id, &cp).await?;

            trace!(
                operation_id = %operation_id,
                "Operation checkpoint marked as completed"
            );
        } else {
            trace!(
                operation_id = %operation_id,
                "No checkpoint found for operation, skipping completion mark"
            );
        }

        Ok(())
    }

    /// Mark an operation checkpoint as failed
    ///
    /// Updates the checkpoint status to Failed in the database and records the failure timestamp.
    /// This enables TTL-based cleanup of failed operations.
    pub async fn mark_operation_failed(
        &self,
        operation_id: &str,
        error: &str,
    ) -> Result<(), StorageError> {
        trace!(
            operation_id = %operation_id,
            error = %error,
            "Marking operation checkpoint as failed"
        );

        // Get current checkpoint
        let checkpoint = self
            .db
            .checkpoint_get(self.project_id, operation_id)
            .await?;

        if let Some(mut cp) = checkpoint {
            cp.status = CheckpointStatus::Failed;
            cp.last_error = Some(error.to_string());
            cp.updated_at = Utc::now().to_rfc3339();
            cp.failed_at = Some(Utc::now().to_rfc3339());
            // A terminal checkpoint must never be picked up as the active
            // operation again.
            cp.active_flag = false;

            self.db.checkpoint_update(self.project_id, &cp).await?;

            trace!(
                operation_id = %operation_id,
                "Operation checkpoint marked as failed"
            );
        } else {
            trace!(
                operation_id = %operation_id,
                "No checkpoint found for operation, skipping failure mark"
            );
        }

        Ok(())
    }

    /// Delete all checkpoint files for an operation
    pub async fn delete_checkpoint_files_by_operation_id(
        &self,
        operation_id: &str,
    ) -> Result<usize, StorageError> {
        self.db
            .checkpoint_files_delete_by_operation(self.project_id, operation_id)
            .await
    }

    /// Delete all checkpoint batches for an operation
    pub async fn delete_checkpoint_batches_by_operation_id(
        &self,
        operation_id: &str,
    ) -> Result<usize, StorageError> {
        self.db
            .checkpoint_batches_delete_by_operation(self.project_id, operation_id)
            .await
    }

    /// Delete all work unit checkpoints for an operation
    pub async fn delete_work_units_by_operation_id(
        &self,
        operation_id: &str,
    ) -> Result<usize, StorageError> {
        self.db
            .work_units_delete_by_operation(self.project_id, operation_id)
            .await
    }

    /// Get all unfinished operations for recovery
    pub async fn get_unfinished_operations(&self) -> Result<Vec<CheckpointRecord>, StorageError> {
        debug!("Retrieving unfinished operations for recovery");

        let operations = self.db.checkpoints_unfinished(self.project_id).await?;

        info!(
            unfinished_count = operations.len(),
            "Unfinished operations retrieved for recovery"
        );

        Ok(operations)
    }

    /// Clear the module progress markers for every file checkpoint of an
    /// operation.
    ///
    /// Module markers are only valid while the operation's candidate
    /// generation survives. A resume whose candidate can no longer be adopted
    /// must clear them so all modules re-execute against the fresh clone;
    /// a successful adoption keeps them and skips already-completed modules.
    pub async fn clear_module_progress(&self, operation_id: &str) -> Result<usize, StorageError> {
        self.db
            .file_checkpoints_clear_module_progress(self.project_id, operation_id)
            .await
    }

    // ---------------------------------------------------------------------------
    // Work unit checkpoint
    // ---------------------------------------------------------------------------

    /// Insert a work unit checkpoint
    pub async fn insert_work_unit(
        &self,
        record: &WorkUnitCheckpointRecord,
    ) -> Result<i64, StorageError> {
        if record.project_id != self.project_id {
            return Err(StorageError::validation(format!(
                "project_id mismatch: expected {} got {}",
                self.project_id, record.project_id
            )));
        }
        self.db.work_unit_insert(record).await
    }

    /// Insert a batch of work unit checkpoints in a single transaction.
    ///
    /// Microbatch loops accumulate their Running records and flush once
    /// instead of paying one transaction per microbatch.
    pub async fn insert_work_units(
        &self,
        records: &[WorkUnitCheckpointRecord],
    ) -> Result<(), StorageError> {
        if records.is_empty() {
            return Ok(());
        }
        for record in records {
            if record.project_id != self.project_id {
                return Err(StorageError::validation(format!(
                    "project_id mismatch: expected {} got {}",
                    self.project_id, record.project_id
                )));
            }
        }
        self.db.work_units_insert_batch(records).await.map(|_| ())
    }

    /// Update work unit status
    pub async fn update_work_unit_status(
        &self,
        operation_id: &str,
        stage: &str,
        work_unit_hash: &str,
        status: WorkUnitStatus,
    ) -> Result<(), StorageError> {
        self.db
            .work_unit_set_status(self.project_id, operation_id, stage, work_unit_hash, status)
            .await
    }

    /// Mark a batch of work units as committed in a single transaction.
    ///
    /// The caller accumulates one hash per successfully persisted microbatch
    /// and flushes once at the end of the stage instead of updating per
    /// microbatch.
    pub async fn update_work_unit_statuses(
        &self,
        operation_id: &str,
        stage: &str,
        work_unit_hashes: &[String],
        status: WorkUnitStatus,
    ) -> Result<(), StorageError> {
        if work_unit_hashes.is_empty() {
            return Ok(());
        }
        for hash in work_unit_hashes {
            self.db
                .work_unit_set_status(self.project_id, operation_id, stage, hash, status)
                .await?;
        }

        Ok(())
    }

    /// Get all work units for an operation and stage
    pub async fn get_work_units(
        &self,
        operation_id: &str,
        stage: &str,
    ) -> Result<Vec<WorkUnitCheckpointRecord>, StorageError> {
        self.db
            .work_units_list(self.project_id, operation_id, stage)
            .await
    }

    /// Get a specific work unit by hash
    pub async fn get_work_unit_by_hash(
        &self,
        operation_id: &str,
        stage: &str,
        work_unit_hash: &str,
    ) -> Result<Option<WorkUnitCheckpointRecord>, StorageError> {
        self.db
            .work_unit_by_hash(self.project_id, operation_id, stage, work_unit_hash)
            .await
    }
}

#[cfg(test)]
mod tests;
