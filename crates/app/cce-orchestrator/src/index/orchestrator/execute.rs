//! Index execution entry and full-index run.

use super::*;
use std::time::Instant;

use crate::error::OrchestratorError;
use crate::index::export_spool::ExportSpool;
use crate::index::options::IndexOptions;
use crate::index::relation_build_spool::RelationBuildSpool;
use crate::index::result::{IndexExecutionOutcome, IndexResult, IndexStageTimings};

impl IndexOrchestrator {
    /// Execute one full index run.
    ///
    /// Every terminal path of a run is settled here: a run that announced a
    /// relation rebuild but produced no generation reports the failure to the
    /// publisher, so the query runtime never stays in the updating state.
    pub async fn execute(
        &mut self,
        options: IndexOptions,
    ) -> Result<IndexResult, OrchestratorError> {
        let outcome = self.execute_index(options).await;

        // A full relation rebuild is announced before the batch phase, so any
        // exit of the run must settle it. The published path clears the flag
        // itself; a leftover flag means the rebuild never produced a
        // generation and the runtime has to leave the updating state.
        if self.relation_rebuilding() {
            let reason = match &outcome {
                Ok(result) => {
                    let errors = result.errors();
                    if errors.is_empty() {
                        "full index ended without a published relation generation".to_string()
                    } else {
                        format!(
                            "full index ended without a published relation generation: {}",
                            errors.join("; ")
                        )
                    }
                }
                Err(error) => error.to_string(),
            };
            self.settle_failed_relation_rebuild(reason).await;
        }

        outcome
    }

    /// Execute indexing with batch processing
    ///
    /// This method uses a batch processing model:
    /// 1. Scan all files first
    /// 2. Split files into batches (controlled by scan_batch_size)
    /// 3. Process each batch and store results immediately
    /// 4. Release memory before next batch
    async fn execute_index(
        &mut self,
        options: IndexOptions,
    ) -> Result<IndexResult, OrchestratorError> {
        let run_started = Instant::now();
        let mut stages = IndexStageTimings::default();
        // Baseline for the run-scoped AST truncation delta: conversion runs
        // on short-lived per-worker parsers, so the process-wide counter is
        // sampled here and the delta is recorded into the manifest at the
        // end of the run.
        let ast_truncated_before = cce_parser::parser::ast_parser::ast_truncated_subtrees();
        // Apply the configured tree limits to the batch parse path.
        // Done once per run so builder call order cannot drop them; the
        // coordinator stores the values and later clones keep them.
        self.file_processor = self
            .file_processor
            .clone()
            .with_ast_max_depth(self.batch_config.ast_max_depth)
            .with_ast_max_nodes(self.batch_config.ast_max_nodes);

        // Initialize relation builder if needed (offloaded to blocking pool)
        if options.build_relations {
            self.init_relation_builder_async(&options).await?;
        }

        let mut errors = Vec::new();

        // Ensure storage backends are ready before processing
        if let Err(e) = self.storage.initialize_vector().await {
            tracing::warn!(error = %e, "Failed to initialize vector collections, vector storage may be unavailable");
            errors.push(format!("Vector initialization failed: {}", e));
        }
        let vector_write_before = self.storage.vector_write_metrics();
        let fulltext_write_before = self.storage.fulltext_write_metrics();
        self.storage.reset_vector_stage_metrics();
        let target_epoch = self.storage.begin_full_index().await?;
        tracing::info!(
            project_id = self.project_id,
            target_epoch,
            "Started project index epoch"
        );

        // Bound the embedding stage so a wedged provider cannot hang the batch
        // loop past its checkpoint-resume window (0 keeps auto-derivation).
        self.storage
            .set_embedding_stage_timeout(self.batch_config.embedding_stage_timeout_secs);
        // Microbatch dispatch overlap for the embedding stage (1 keeps the
        // historical sequential loop).
        self.storage.set_embedding_microbatch_concurrency(
            self.batch_config.embedding_microbatch_concurrency,
        );

        // ===== CHECKPOINT RECOVERY (before creating new operation) =====
        // Check if we can resume from a previous checkpoint FIRST,
        // before creating a new operation/checkpoint.
        let scan_options = self.build_scan_options(&options);
        let batch_size = self.batch_config.scan_batch_size;

        let scan_started = Instant::now();
        let (file_indexer, recovered_start_batch, operation_id) = self
            .recover_file_indexer(&options.root_dir, batch_size, &scan_options)
            .await?;
        let mut start_batch = recovered_start_batch;

        // Pass checkpoint context to storage coordinator for work-unit-level tracking
        self.storage
            .set_checkpoint_context(self.checkpoint_manager.clone(), Some(operation_id.clone()));
        self.storage.begin_project_manifest(&operation_id).await?;

        if options.build_relations {
            self.begin_relation_rebuild(&operation_id).await;
        }

        // Create file rows for the candidate epoch before summaries, entities
        // and chunks reference them. The change-detector hashes remain
        // unpublished until the project manifest is activated.
        let mut file_record_error = None;
        let manifest_batches = file_indexer.total_batches()?;
        for batch_index in 0..manifest_batches {
            let batch = match file_indexer.get_batch(batch_index) {
                Ok(batch) => batch,
                Err(error) => {
                    file_record_error = Some(error);
                    break;
                }
            };
            if let Err(error) = self.storage.ensure_file_records(&batch).await {
                file_record_error = Some(error.to_string());
                break;
            }
        }
        if let Some(error) = file_record_error {
            if let Err(manifest_error) = self
                .storage
                .fail_project_manifest(
                    &operation_id,
                    &format!("failed to publish file hashes: {error}"),
                )
                .await
            {
                tracing::error!(
                    operation_id = %operation_id,
                    error = %manifest_error,
                    "Failed to mark project manifest failed after file record publication error"
                );
            }
            return Err(OrchestratorError::index("file_records", error));
        }

        // Validate content hash for all completed batches.
        // When content hash mismatches, move the recovery boundary backwards
        // so those batches get re-processed.
        start_batch = self
            .validate_recovered_hashes(&file_indexer, &operation_id, &options, start_batch)
            .await?;
        stages.scan_ms = scan_started.elapsed().as_millis() as u64;
        stages.rss_after_scan_kb = cce_utils::rss_kb().unwrap_or(0);
        stages.rss_file_after_scan_kb = cce_utils::rss_file_kb().unwrap_or(0);

        let total_files = file_indexer.file_count()?;
        let total_batches = file_indexer.total_batches()?;

        tracing::info!(
            "Found {} files to index, processing in batches of {} (file_list_hash: {})",
            total_files,
            batch_size,
            file_indexer.file_list_hash()
        );
        if total_files == 0 {
            tracing::warn!(
                root = %options.root_dir.display(),
                extensions = ?options.extensions,
                "Scan selected no files; the index will be empty. \
                 Check that the configured extensions cover the project languages."
            );
        }

        if start_batch > 0 {
            tracing::info!(
                "Recovering from checkpoint: resuming from batch {}/{}",
                start_batch,
                total_batches
            );
        }

        let mut relation_spool = if options.build_relations {
            let transient = self.create_relation_builder()?;
            let symbols = transient.create_project_symbol_table(&options.root_dir);
            Some(
                RelationBuildSpool::new(self.project_id, &options.root_dir, symbols).map_err(
                    |error| {
                        OrchestratorError::index(
                            "relation_build_spool",
                            format!("Failed to create relation build spool: {error}"),
                        )
                    },
                )?,
            )
        } else {
            None
        };

        let export_spool = if self.nl_exporter.is_some() {
            Some(
                ExportSpool::new(self.project_id, &options.root_dir).map_err(|error| {
                    OrchestratorError::index(
                        "export_spool",
                        format!("Failed to create export spool: {error}"),
                    )
                })?,
            )
        } else {
            None
        };

        // Rehydrate only one recovered parsed file at a time. The completed
        // portion of a resumed operation must take part in the final graph,
        // but must not recreate the old all-files in-memory cache.
        if start_batch > 0 && options.build_relations {
            self.replay_recovered_relations(
                &file_indexer,
                &operation_id,
                start_batch,
                relation_spool.as_mut(),
            )
            .await?;
        }

        self.state_tracker
            .start_full_index_for_operation(
                operation_id.clone(),
                total_files,
                batch_size,
                options.root_dir.to_string_lossy().to_string(),
            )
            .await;
        if recovered_start_batch > 0 {
            self.state_tracker.restore_operation(&operation_id).await;
        }
        self.state_tracker.begin_deferred_persistence().await;

        // Determine output mode based on configured storage backends
        let output_mode = self.determine_output_mode(&options)?;
        tracing::info!("Using output mode: {:?}", output_mode);

        // The pre-context errors (at most the vector init failure) enter
        // the same capped list so every error counts toward one total.
        let mut ctx = FullIndexContext {
            operation_id: operation_id.clone(),
            file_indexer,
            start_batch,
            total_files,
            total_batches,
            relation_spool,
            export_spool,
            errors: CappedErrors::from_vec(errors),
            total_indexed: 0,
            total_failed: 0,
            total_degraded: 0,
            total_skipped_permanent: 0,
            total_entities: 0,
            total_vectors: 0,
            circuit_open: false,
            all_batches_completed: true,
            published_relation_epoch: None,
            stages,
        };

        // Paths the scanner skipped with errors (unreadable directories,
        // unprocessable files) are silent data loss: surface every one of
        // them in the index result and keep the manifest unactivated so
        // downstream readers never mistake a partial scan for a complete one.
        for failure in ctx.file_indexer.scan_failures() {
            tracing::warn!(
                path = %failure.path.display(),
                reason = %failure.reason,
                "Scanner skipped a path with an error"
            );
            ctx.errors.push(format!(
                "Scan skipped {}: {}",
                failure.path.display(),
                failure.reason
            ));
            ctx.all_batches_completed = false;
        }

        // On resume, accumulate the chunks of batches completed in the previous
        // run so their documents are exported once at the end (they were never
        // exported because export now runs after relation finalize).
        if start_batch > 0 && self.nl_exporter.is_some() {
            self.accumulate_recovered_export(&mut ctx).await?;
        }

        // Process files in batches using FileIndexer for deterministic batch boundaries
        self.run_batch_loop(&mut ctx, &options, output_mode).await?;
        ctx.stages
            .record_vector_write_delta(vector_write_before, self.storage.vector_write_metrics());
        ctx.stages.record_fulltext_write_delta(
            fulltext_write_before,
            self.storage.fulltext_write_metrics(),
        );
        ctx.stages
            .record_vector_stage_metrics(self.storage.vector_stage_metrics());
        ctx.stages.rss_after_batches_kb = cce_utils::rss_kb().unwrap_or(0);
        ctx.stages.rss_file_after_batches_kb = cce_utils::rss_file_kb().unwrap_or(0);

        // Rebuild against one complete symbol snapshot. Parsed relation inputs
        // are replayed from the operation-local spool so peak memory remains
        // bounded by one parsed file plus the final relation index.
        let relation_started = Instant::now();
        if ctx.all_batches_completed && options.build_relations {
            self.build_and_publish_relations(&mut ctx).await?;
        }

        // Finalize relation index and wire up export enhancements in the correct order.
        // This guarantees relation data is fully resolved before derived consumers use it.
        let finalize_started = Instant::now();
        let total_relations = self.finalize_index();
        ctx.stages.finalize_index_ms = finalize_started.elapsed().as_millis() as u64;
        ctx.stages.relation_ms = relation_started.elapsed().as_millis() as u64;
        ctx.stages.rss_after_relation_kb = cce_utils::rss_kb().unwrap_or(0);
        ctx.stages.rss_file_after_relation_kb = cce_utils::rss_file_kb().unwrap_or(0);
        // Reclaim between the relation finalize and the export stage so
        // build transients do not compound with export buffers. The action
        // updates the process-wide governor so the reduction is shared with
        // subsequent stages and concurrent tasks.
        let relation_action = cce_utils::trim_allocator_if_rss_above(
            self.batch_config.rss_ceiling_kb,
            self.batch_config.arena_trim_rss_threshold_kb,
        );
        if let cce_utils::AllocatorTrimAction::Governor { rss_kb, heap_kb } = relation_action {
            tracing::warn!(
                rss_kb,
                heap_kb,
                ceiling_kb = self.batch_config.rss_ceiling_kb,
                "relation finalize heap RSS above governor ceiling; reclaimed and reducing concurrency"
            );
        }
        cce_utils::apply_pressure_action(relation_action);

        // Export NL documents after the relation index is finalized so
        // relation enhancement is active. Only runs when every batch succeeded
        // (the accumulated chunks reflect complete data).
        if let Some(spool) = ctx.export_spool.as_ref() {
            ctx.stages.export_spool_entries = spool.entry_count() as u64;
            ctx.stages.export_spool_bytes = spool.encoded_bytes();
        }
        ctx.stages.scan_retained_bytes = ctx.file_indexer.retained_bytes().retained_bytes();
        ctx.stages.scan_retained_hits = ctx.file_indexer.retained_bytes().hits();
        if let Some(cm) = &self.checkpoint_manager {
            ctx.stages.checkpoint_encoded_bytes = cm.encoded_checkpoint_bytes();
        }
        let export_started = Instant::now();
        if ctx.all_batches_completed
            && ctx
                .export_spool
                .as_ref()
                .is_some_and(|spool| !spool.is_empty())
        {
            self.export_nl_documents(&mut ctx).await?;
        }
        ctx.stages.export_ms = export_started.elapsed().as_millis() as u64;

        let manifest_started = Instant::now();
        self.finalize_manifest(&mut ctx).await?;
        ctx.stages.manifest_ms = manifest_started.elapsed().as_millis() as u64;
        self.state_tracker.end_deferred_persistence().await;
        // Final reclamation before the closing water marks so a long-run
        // server does not idle on build-stage arena retention. The action
        // updates the process-wide governor for subsequent runs.
        let final_action = cce_utils::trim_allocator_if_rss_above(
            self.batch_config.rss_ceiling_kb,
            self.batch_config.arena_trim_rss_threshold_kb,
        );
        if let cce_utils::AllocatorTrimAction::Governor { rss_kb, heap_kb } = final_action {
            tracing::warn!(
                rss_kb,
                heap_kb,
                ceiling_kb = self.batch_config.rss_ceiling_kb,
                "index finalize heap RSS above governor ceiling; reclaimed and reducing concurrency"
            );
        }
        cce_utils::apply_pressure_action(final_action);
        ctx.stages.rss_final_kb = cce_utils::rss_kb().unwrap_or(0);
        ctx.stages.rss_file_final_kb = cce_utils::rss_file_kb().unwrap_or(0);
        ctx.stages.rss_peak_process_kb = cce_utils::peak_rss_kb().unwrap_or(0);

        // Bound metering for the manifest: the new fields stay zero unless
        // the corresponding backend ran, so default runs keep their shape
        // and only gain counters.
        // AST depth-cap truncations during the run (batch parsing plus the
        // relation fallback path share the process-wide counter).
        ctx.stages.ast_truncated_subtrees =
            cce_parser::parser::ast_parser::ast_truncated_subtrees()
                .saturating_sub(ast_truncated_before);
        // BM25 writer heap budget: recorded so the bound choice is visible;
        // the writer itself flushes segments against this budget.
        if let Some(store) = self.storage.fulltext_store()
            && let Some(local) = store.as_local()
        {
            ctx.stages.bm25_writer_memory_budget_bytes = local.writer_memory_budget_bytes();
        }
        // Metadata disk size: the bound lives on this growth and its page
        // cache, not on heap eviction. Remote backends report zero.
        let metadata_bytes = match self.storage.metadata_store() {
            Some(cce_storage_common::metadb::MetadataBackendStore::Local(client)) => {
                client.db_file_bytes()
            }
            _ => 0,
        };
        ctx.stages.metadata_db_bytes = metadata_bytes;
        let warn_per_file = self.batch_config.metadata_size_warn_bytes_per_file;
        if warn_per_file > 0 && ctx.total_indexed > 0 {
            let per_file = metadata_bytes / ctx.total_indexed as u64;
            if per_file > warn_per_file {
                tracing::warn!(
                    metadata_bytes,
                    per_file,
                    threshold = warn_per_file,
                    "metadata database growth over the per-file warning threshold"
                );
            }
        }
        // Create result with accumulated values
        // Any collected error (scanner skips, file failures, storage faults,
        // finalize issues) makes the run Incomplete: `errors` is only exposed
        // through that variant, so a Success outcome must mean the error list
        // is genuinely empty.
        ctx.stages.error_detail_truncated = ctx.errors.overflow();
        if ctx.errors.overflow() > 0 {
            tracing::warn!(
                overflow = ctx.errors.overflow(),
                "Index error details capped; overflow counted, not stored"
            );
        }
        let outcome = if ctx.all_batches_completed && ctx.errors.is_empty() {
            IndexExecutionOutcome::Success
        } else {
            IndexExecutionOutcome::Incomplete {
                errors: ctx.errors.details().to_vec(),
            }
        };
        let result = IndexResult {
            total_files,
            indexed_files: ctx.total_indexed,
            failed_files: ctx.total_failed,
            degraded_files: ctx.total_degraded,
            skipped_permanent: ctx.total_skipped_permanent,
            total_entities: ctx.total_entities,
            total_relations,
            total_vectors: ctx.total_vectors,
            total_tokens: 0,
            circuit_open: ctx.circuit_open,
            outcome,
            elapsed_ms: run_started.elapsed().as_millis() as u64,
            stages: ctx.stages.clone(),
        };

        tracing::info!(
            "Indexing complete: {} files, {} entities, {} relations, {} vectors",
            result.indexed_files,
            result.total_entities,
            result.total_relations,
            result.total_vectors
        );

        // Mark operation checkpoint as completed after successful full index
        if ctx.all_batches_completed {
            if let Some(cm) = self.checkpoint_manager.as_ref() {
                if let Err(e) = cm.mark_operation_completed(&ctx.operation_id).await {
                    tracing::warn!(
                        error = %e,
                        operation_id = %ctx.operation_id,
                        "Failed to mark operation checkpoint as completed"
                    );
                } else {
                    tracing::info!(
                        operation_id = %ctx.operation_id,
                        "Operation checkpoint marked as completed"
                    );
                }
            }
        } else {
            tracing::warn!(
                operation_id = %ctx.operation_id,
                "Index operation remains resumable because one or more batches failed"
            );
        }

        Ok(result)
    }
}
