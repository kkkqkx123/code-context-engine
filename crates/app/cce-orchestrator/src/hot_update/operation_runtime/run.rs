//! Operation execution.

use super::*;
use std::collections::HashMap;

use cce_types::OperationKind;

use super::super::change::FileChangeType;
use super::super::coordinator::coalesce_pending_changes;
use super::super::error::{HotUpdateError, Result};
use super::super::processors::UpdateProcessor;
use crate::operation::checkpoint::CreateCheckpointParams;
use crate::operation::{
    AggregatedMetrics, ModuleFailure, OperationContext, OperationResult, OperationStatus,
    OperationSummary, OperationType,
};

impl HotUpdateOperationRuntime {
    pub async fn run_operation(
        &self,
        ctx: &mut OperationContext,
        processors: &[&dyn UpdateProcessor],
    ) -> Result<OperationResult> {
        // Configuration changes take priority over file changes and recovery:
        // a pending config change must be applied before any subsequent hot
        // update rebuilds under the old resolution semantics. The coordinator
        // drives one operation per config path; the background processor also
        // drains the queue so watch mode applies pending config changes even
        // without an explicit reload call.
        if ctx.operation_type == OperationType::ConfigChange {
            let config_path = ctx.config_path.clone().ok_or_else(|| {
                HotUpdateError::hot_update(
                    "ConfigChange operation requires a config path".to_string(),
                )
            })?;
            return self
                .run_config_change_operation(ctx, processors, &config_path)
                .await;
        }
        if self.has_pending_config_changes().await {
            let Some(config_path) = self.take_one_config_change().await else {
                return Err(HotUpdateError::hot_update(
                    "Pending config change vanished before it could be applied".to_string(),
                ));
            };
            ctx.operation_type = OperationType::ConfigChange;
            ctx.config_path = Some(config_path.clone());
            return self
                .run_config_change_operation(ctx, processors, &config_path)
                .await;
        }

        // Try to resume an incomplete operation from its checkpoint before
        // starting a fresh one.
        if let Some(recovered_operation_id) = self.try_recover_operation(ctx).await? {
            ctx.operation_id = recovered_operation_id;
            return self.resume_operation(ctx, None, processors).await;
        }

        // Register a new operation only after recovery has been ruled out.
        if let Some(ref coordinator) = self.operation_coordinator {
            let root_dir = self
                .watch_root
                .as_ref()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|| ".".to_string());
            coordinator
                .request_hot_update(ctx.operation_id.clone(), root_dir)
                .await
                .map_err(|e| {
                    HotUpdateError::hot_update(format!(
                        "Failed to request hot-update operation: {}",
                        e
                    ))
                })?;

            // Dequeue to acquire exclusive execution right.
            // If another operation is active (e.g. full index), this hot-update
            // is rejected; the caller should retry on the next watcher notification.
            coordinator
                .execute_next_operation()
                .await
                .map_err(|e| {
                    HotUpdateError::hot_update(format!(
                        "Failed to dequeue hot-update operation: {}",
                        e
                    ))
                })?
                .ok_or_else(|| {
                    HotUpdateError::hot_update(
                        "Cannot execute hot-update: another operation is active".to_string(),
                    )
                })?;
        }

        let _heartbeat_guard = self.spawn_heartbeat_guard(&ctx.operation_id);

        // Create the operation checkpoint before any parsing so a crash during
        // change detection/parsing can be recovered on restart. The changed
        // files are filled in once parsing completes.
        if let Some(ref cm) = self.checkpoint_manager {
            let root_dir = self
                .watch_root
                .as_ref()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|| ".".to_string());
            cm.create_checkpoint(CreateCheckpointParams {
                operation_id: &ctx.operation_id,
                operation_type: OperationKind::HotUpdate,
                root_dir: &root_dir,
                total_files: 0,
                batch_size: 1,
                file_list_hash: "",
            })
            .await
            .map_err(|e| {
                HotUpdateError::hot_update(format!("Failed to create early checkpoint: {}", e))
            })?;
        }

        // Detect the changed files: prefer pending watch events, otherwise fall
        // back to a cache scan. If the bounded watch queue overflowed (or the
        // upstream event channel dropped events), a partial event list would
        // silently miss files, so a full filesystem scan is required instead.
        // The change detector only re-hashes files whose size/mtime
        // differ from the cache, so the fallback stays cheap in practice.
        let needs_full_rescan = self.pending_watch_changes.needs_full_rescan();
        if needs_full_rescan && let Some(ref metrics) = self.metrics {
            metrics.record_full_rescan_fallback();
        }
        let pending_paths = self.pending_watch_changes.take().await;

        // Coalesce duplicate paths: one file write usually yields several
        // watch events (create + modify), and each event would otherwise parse
        // and index the same file multiple times in one operation. The first
        // occurrence keeps its position (deterministic processing order), and
        // the last event's deletion flag wins because it describes the most
        // recent on-disk state.
        let pending_paths = coalesce_pending_changes(pending_paths);

        let mut batch_result = if needs_full_rescan {
            self.update().await?
        } else if !pending_paths.is_empty() {
            self.process_watch_paths(&pending_paths).await?
        } else {
            self.update().await?
        };

        if !batch_result.has_changes() {
            if let Some(ref coordinator) = self.operation_coordinator {
                coordinator.complete_operation().await.map_err(|e| {
                    HotUpdateError::hot_update(format!(
                        "Failed to complete operation when no changes: {}",
                        e
                    ))
                })?;
            }
            // The early checkpoint created before change detection must not
            // linger as in_progress: a later run would otherwise "resume" the
            // empty operation, clone the active generation and publish a
            // pointless new epoch. Marking it completed also lets the TTL
            // cleanup retire it later.
            if let Some(ref cm) = self.checkpoint_manager
                && let Err(error) = cm.mark_operation_completed(&ctx.operation_id).await
            {
                tracing::warn!(
                    operation_id = %ctx.operation_id,
                    error = %error,
                    "Failed to mark no-change checkpoint completed"
                );
            }
            return Ok(OperationResult {
                operation_id: ctx.operation_id.clone(),
                status: OperationStatus::Completed,
                summary: OperationSummary {
                    total_files_processed: 0,
                    total_files_failed: 0,
                    total_modules_retried: 0,
                    total_duration_ms: ctx.elapsed_ms(),
                    can_resume: false,
                },
                failed_modules: Vec::new(),
                metrics: AggregatedMetrics::default(),
            });
        }

        // Create the batch checkpoint (FK parent of the per-file checkpoints)
        // and merge the changed files into the early operation checkpoint.
        if let Some(ref cm) = self.checkpoint_manager {
            let changed_files: Vec<String> = batch_result
                .file_changes
                .iter()
                .map(|c| c.path.to_string_lossy().to_string())
                .chain(
                    batch_result
                        .parse_results
                        .iter()
                        .map(|pr| pr.file_path.to_string_lossy().to_string()),
                )
                .collect();

            let first_file = changed_files.first().cloned().unwrap_or_default();
            let last_file = changed_files.last().cloned().unwrap_or_default();

            cm.create_batch_checkpoint(
                &ctx.operation_id,
                0,
                &first_file,
                &last_file,
                changed_files.len() as u32,
            )
            .await
            .map_err(|e| {
                HotUpdateError::hot_update(format!("Failed to create batch checkpoint: {}", e))
            })?;

            self.persist_hot_parse_checkpoints(ctx, &batch_result, cm)
                .await?;
        }

        // Execute the configured processors (embedding, bm25, relation,
        // summary, nl_document). Track per-file module status for diagnostics.
        let mut all_file_paths: Vec<String> = batch_result
            .file_changes
            .iter()
            .map(|c| c.path.to_string_lossy().to_string())
            .collect();
        for pr in &batch_result.parse_results {
            let path = pr.file_path.to_string_lossy().to_string();
            if !all_file_paths.contains(&path) {
                all_file_paths.push(path);
            }
        }
        let mut file_module_status: HashMap<String, HashMap<String, bool>> = HashMap::new();
        for path in &all_file_paths {
            let mut modules = HashMap::new();
            modules.insert("relation".to_string(), false);
            modules.insert("summary".to_string(), false);
            modules.insert("embedding".to_string(), false);
            modules.insert("bm25".to_string(), false);
            modules.insert("export".to_string(), false);
            file_module_status.insert(path.clone(), modules);
        }

        // Prepare every enabled processor so the shared candidate generation is
        // set up (idempotently) before any writes. Each processor owns only its
        // own derived state; storage-backed processors share one candidate.
        let mut all_failures = Vec::new();
        let mut processor_failed = false;
        let enabled_processors: Vec<&dyn UpdateProcessor> = processors
            .iter()
            .copied()
            .filter(|processor| processor.is_enabled())
            .collect();
        for processor in &enabled_processors {
            if let Err(error) = processor.prepare_operation(ctx).await {
                processor_failed = true;
                all_failures.push(ModuleFailure {
                    file_path: String::new(),
                    module_name: processor.name().to_string(),
                    error: error.to_string(),
                    retry_count: 0,
                    next_retry_time: None,
                });
                tracing::error!(
                    processor = processor.name(),
                    error = %error,
                    "Failed to prepare hot-update candidate"
                );
            }
        }

        if !processor_failed {
            for processor in processors {
                let processor_name = processor.name().to_string();
                if processor.is_enabled() {
                    match processor.process_operation(ctx, &mut batch_result).await {
                        Ok(result) => {
                            // Mark module success for files without failures
                            for file_path in &all_file_paths {
                                if let Some(modules) = file_module_status.get_mut(file_path)
                                    && let Some(status) = modules.get_mut(&processor_name)
                                {
                                    let has_failure = result.failed_modules.iter().any(|f| {
                                        f.file_path == *file_path && f.module_name == processor_name
                                    });
                                    *status = !has_failure;
                                }
                            }

                            all_failures.extend(result.failed_modules.clone());
                        }
                        Err(e) => {
                            processor_failed = true;
                            // A processor-level error carries no per-file
                            // attribution: broadcast the failure to every
                            // file in the operation so per-file module
                            // status, resume bookkeeping, and the operation's
                            // failed_count all reflect the affected files.
                            for file_path in &all_file_paths {
                                all_failures.push(ModuleFailure {
                                    file_path: file_path.clone(),
                                    module_name: processor.name().to_string(),
                                    error: format!(
                                        "Processor {} failed without per-file detail: {e}",
                                        processor.name()
                                    ),
                                    retry_count: 0,
                                    next_retry_time: None,
                                });
                                if let Some(modules) = file_module_status.get_mut(file_path)
                                    && let Some(status) = modules.get_mut(&processor_name)
                                {
                                    *status = false;
                                }
                            }
                            tracing::error!(
                                processor = processor.name(),
                                error = %e,
                                files = all_file_paths.len(),
                                "Processor failed without per-file detail; failure attributed to all operation files"
                            );
                        }
                    }
                } else {
                    // Mark disabled processor as skipped for diagnostic consistency
                    for file_path in &all_file_paths {
                        if let Some(modules) = file_module_status.get_mut(file_path)
                            && let Some(status) = modules.get_mut(&processor_name)
                        {
                            *status = true;
                        }
                    }
                }
            }
        }

        // Persist generated summaries into the parse checkpoints. The early
        // checkpoint persistence ran before the summary processor, so the
        // envelopes carried no `file_summary`; this pass re-persists them so a
        // crash between summary generation and operation completion lets a
        // resumed run reuse the summaries instead of regenerating them.
        if let Some(ref cm) = self.checkpoint_manager
            && let Err(error) = self
                .persist_summaries_to_checkpoints(ctx, &batch_result, cm)
                .await
        {
            tracing::warn!(
                operation_id = %ctx.operation_id,
                error = %error,
                "Failed to persist summaries into checkpoints"
            );
        }

        if !processor_failed && all_failures.is_empty() {
            // Commit every enabled processor in order. Storage-backed
            // processors share one candidate and `activate` is idempotent for
            // the same operation, so sequential commits are safe.
            for processor in &enabled_processors {
                if let Err(error) = processor.commit_operation(ctx).await {
                    processor_failed = true;
                    all_failures.push(ModuleFailure {
                        file_path: String::new(),
                        module_name: processor.name().to_string(),
                        error: error.to_string(),
                        retry_count: 0,
                        next_retry_time: None,
                    });
                    tracing::error!(
                        processor = processor.name(),
                        error = %error,
                        "Failed to activate hot-update candidate"
                    );
                }
            }
        }

        if processor_failed || !all_failures.is_empty() {
            for processor in &enabled_processors {
                if let Err(error) = processor
                    .abort_operation(ctx, "one or more hot-update stages failed")
                    .await
                {
                    all_failures.push(ModuleFailure {
                        file_path: String::new(),
                        module_name: processor.name().to_string(),
                        error: format!("failed to retire candidate: {error}"),
                        retry_count: 0,
                        next_retry_time: None,
                    });
                }
            }
        }

        // A file hash is the publication marker. Commit it only after every
        // processor completed, otherwise the next scan must retry the file.
        if !processor_failed && all_failures.is_empty() {
            let published_paths: Vec<_> = batch_result
                .parse_results
                .iter()
                .map(|result| result.file_path.clone())
                .collect();
            let deleted_paths: Vec<_> = batch_result
                .file_changes
                .iter()
                .filter(|c| matches!(c.change_type, FileChangeType::Deleted))
                .map(|c| c.path.clone())
                .collect();
            self.commit_file_hashes(&published_paths, &deleted_paths)
                .await?;

            // Mark checkpoint as completed on full success
            if let Some(ref cm) = self.checkpoint_manager {
                cm.mark_operation_completed(&ctx.operation_id)
                    .await
                    .map_err(|e| {
                        HotUpdateError::hot_update(format!(
                            "Failed to mark checkpoint completed: {}",
                            e
                        ))
                    })?;
            }
        } else {
            // Failure path must never leave the queue deadlocked: clear the
            // active flag by operation_id so a subsequent dequeue can proceed
            // without waiting for a restart or heartbeat timeout. The
            // checkpoint stays resumable (InProgress) on purpose: failed
            // modules are retried by the next scan, which reuses the stored
            // parsed envelopes instead of re-reading the sources.
            if let Some(ref coordinator) = self.operation_coordinator
                && let Err(error) = coordinator
                    .clear_active_by_operation(&ctx.operation_id)
                    .await
            {
                tracing::warn!(
                    operation_id = %ctx.operation_id,
                    error = %error,
                    "Failed to clear active flag after hot-update failure"
                );
            }
        }

        // Finalize the operation result (status, failures, metrics).
        let result = self
            .finalize_operation(ctx, &batch_result, all_failures)
            .await?;

        // Mark operation as completed in coordinator (if available)
        if !processor_failed
            && result.failed_modules.is_empty()
            && let Some(ref coordinator) = self.operation_coordinator
        {
            coordinator.complete_operation().await.map_err(|e| {
                HotUpdateError::hot_update(format!(
                    "Failed to complete operation in coordinator: {}",
                    e
                ))
            })?;
        }

        Ok(result)
    }
}
