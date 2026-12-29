//! Deferred write commits.

use super::*;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use crate::CheckpointManager;
use crate::index::storage_coordinator::bm25::StagedBm25Write;
use crate::index::storage_coordinator::vector::StagedVectorWrite;
use crate::operation::checkpoint::{ParsedCheckpointPayload, decode_parsed_checkpoint};
use cce_types::{OutputMode, ParsedFile};

use super::super::{FullIndexContext, IndexOrchestrator};
use crate::error::OrchestratorError;

use crate::index::options::IndexOptions;
use crate::index::orchestrator::batch::result::{BatchAction, BatchResult, classify_batch_action};
use crate::index_state::{IndexPhase, ModuleType, ModuleUpdateState, TrackerFailure};

impl IndexOrchestrator {
    #[allow(clippy::too_many_arguments)]
    async fn commit_deferred_writes(
        &self,
        ctx: &mut FullIndexContext,
        checkpoint_manager: &Option<Arc<CheckpointManager>>,
        operation_id: &str,
        vector_staged: Option<&mut StagedVectorWrite>,
        staged_bm25: &mut StagedBm25Write,
        pending_batches: &mut Vec<usize>,
        pending_vector_paths: &mut Vec<PathBuf>,
        pending_bm25_paths: &mut Vec<PathBuf>,
        pending_completed_paths: &mut Vec<PathBuf>,
        advance_through: Option<usize>,
    ) -> Result<(), OrchestratorError> {
        let started = Instant::now();
        if let Some(staged) = vector_staged {
            self.storage.commit_staged_vectors(staged).await?;
        }
        if !staged_bm25.is_empty() {
            self.storage.commit_staged_bm25(staged_bm25).await?;
            *staged_bm25 = StagedBm25Write::default();
        }

        let vector_paths: HashSet<_> = pending_vector_paths.drain(..).collect();
        for path in vector_paths {
            self.state_tracker
                .mark_success(Path::new(&path), ModuleType::Embedding)
                .await
                .unwrap_or_else(|e| tracing::warn!(error = %e, "State tracking operation failed"));
            self.state_tracker
                .mark_phase_complete(&[path], IndexPhase::Embedding)
                .await
                .unwrap_or_else(|e| tracing::warn!(error = %e, "State tracking operation failed"));
        }
        let bm25_paths: HashSet<_> = pending_bm25_paths.drain(..).collect();
        for path in bm25_paths {
            self.state_tracker
                .mark_success(Path::new(&path), ModuleType::Bm25)
                .await
                .unwrap_or_else(|e| tracing::warn!(error = %e, "State tracking operation failed"));
        }
        let completed_paths: HashSet<_> = pending_completed_paths.drain(..).collect();
        for path in completed_paths {
            self.state_tracker
                .mark_phase_complete(&[path], IndexPhase::Completed)
                .await
                .unwrap_or_else(|e| tracing::warn!(error = %e, "State tracking operation failed"));
        }

        if let (Some(cm), Some(target)) = (checkpoint_manager.as_ref(), advance_through) {
            let last = pending_batches.iter().copied().max().unwrap_or(target);
            cm.update_current_batch_index(operation_id, (last + 1) as u32)
                .await
                .map_err(|e| {
                    OrchestratorError::index(
                        "checkpoint_batch_index",
                        format!("Failed to advance batch checkpoint: {e}"),
                    )
                })?;
        }
        pending_batches.clear();
        ctx.stages.write_commit_ms += started.elapsed().as_millis() as u64;
        Ok(())
    }

    /// Process all remaining batches in the deterministic batch loop.
    ///
    /// Results are stored immediately per batch so memory usage stays bounded
    /// by the batch size. Chunks and summaries are accumulated into `ctx` so
    /// the NL document export can run once after the relation index is
    /// finalized.
    pub(crate) async fn run_batch_loop(
        &mut self,
        ctx: &mut FullIndexContext,
        options: &IndexOptions,
        output_mode: OutputMode,
    ) -> Result<(), OrchestratorError> {
        let checkpoint_manager = self.checkpoint_manager.clone();
        let operation_id = ctx.operation_id.clone();
        let batch_size = self.batch_config.scan_batch_size;
        let root_dir = options.root_dir.to_string_lossy().to_string();
        let batch_loop_started = Instant::now();
        let mut vector_staged = self.storage.vector().cloned().map(StagedVectorWrite::new);
        let mut staged_bm25 = StagedBm25Write::default();
        let mut pending_batches: Vec<usize> = Vec::new();
        let mut pending_vector_paths: Vec<PathBuf> = Vec::new();
        let mut pending_bm25_paths: Vec<PathBuf> = Vec::new();
        let mut pending_completed_paths: Vec<PathBuf> = Vec::new();
        let mut source_entity_ids: std::collections::HashMap<(String, i64), i64> =
            std::collections::HashMap::new();
        let mut source_entity_id_peak = 0u64;
        let mut seen_body_hashes: HashSet<u64> = HashSet::new();
        // Current concurrency reduction level applied by the governor.
        // Escalation follows each ceiling hit; recovery steps back down one
        // level per batch once pressure drops below the trim threshold.
        let mut governor_shift: u32 = 0;

        for batch_idx in ctx.start_batch..ctx.total_batches {
            ctx.stages.batches += 1;
            let state_started = Instant::now();
            self.state_tracker.flush_deferred_persistence().await;
            ctx.stages.state_projection_ms += state_started.elapsed().as_millis() as u64;
            let setup_started = Instant::now();
            let batch = match ctx.file_indexer.get_batch(batch_idx) {
                Ok(b) => b,
                Err(e) => {
                    tracing::error!("Failed to get batch {}: {}", batch_idx, e);
                    ctx.errors
                        .push(format!("Failed to get batch {}: {}", batch_idx, e));
                    ctx.all_batches_completed = false;
                    break;
                }
            };
            let batch_paths: Vec<_> = batch.iter().map(|f| f.path.clone()).collect();
            let batch_num = batch_idx + 1;
            self.storage.begin_batch(batch_num as i64).await?;
            ctx.stages.batch_dispatch_ms += setup_started.elapsed().as_millis() as u64;

            // Create state tracking for this batch
            let state_started = Instant::now();
            self.state_tracker
                .create_full_index_batch(
                    &batch_paths,
                    batch_idx,
                    ctx.total_batches,
                    batch_size,
                    root_dir.clone(),
                )
                .await;
            ctx.stages.state_projection_ms += state_started.elapsed().as_millis() as u64;

            // Create batch checkpoint for foreign key constraint
            let checkpoint_started = Instant::now();
            if let Some(ref cm) = checkpoint_manager {
                let first_file = batch
                    .first()
                    .map(|f| f.path.to_string_lossy().to_string())
                    .unwrap_or_default();
                let last_file = batch
                    .last()
                    .map(|f| f.path.to_string_lossy().to_string())
                    .unwrap_or_default();
                if let Err(e) = cm
                    .create_batch_checkpoint(
                        &operation_id,
                        batch_idx as u32,
                        &first_file,
                        &last_file,
                        batch.len() as u32,
                    )
                    .await
                {
                    ctx.errors.push(format!(
                        "Failed to create batch checkpoint for batch {}: {}",
                        batch_idx, e
                    ));
                    ctx.all_batches_completed = false;
                    break;
                }
            }

            // Process files in this batch concurrently with path-aware mode
            let recovered_parsed: HashMap<String, ParsedFile> =
                if let Some(cm) = checkpoint_manager.as_ref() {
                    let checkpoint_files =
                        match cm.get_batch_files(&operation_id, batch_idx as u32).await {
                            Ok(files) => files,
                            Err(e) => {
                                ctx.errors.push(format!(
                                    "Failed to load checkpoint files for batch {}: {}",
                                    batch_idx, e
                                ));
                                ctx.all_batches_completed = false;
                                break;
                            }
                        };
                    checkpoint_files
                        .into_iter()
                        .filter_map(|record| {
                            let entry = batch.iter().find(|entry| {
                                entry.path.to_string_lossy().as_ref() == record.file_path
                            })?;
                            if record.content_hash != entry.content_hash {
                                return None;
                            }
                            let payload = decode_parsed_checkpoint(record.parsed_data.as_deref()?)?;
                            if !payload.is_compatible() {
                                return None;
                            }
                            let ParsedCheckpointPayload::Parsed(envelope) = payload else {
                                return None;
                            };
                            Some((record.file_path, envelope.parsed_file))
                        })
                        .collect()
                } else {
                    HashMap::new()
                };
            ctx.stages.checkpoint_ms += checkpoint_started.elapsed().as_millis() as u64;
            ctx.stages.batch_setup_ms += setup_started.elapsed().as_millis() as u64;

            // Byte-bounded processing waves: the manifest batch stays the
            // checkpoint and storage unit, but its files are processed in
            // waves cut by accumulated source bytes so the in-flight parse
            // expansion stays bounded no matter how uneven file sizes are.
            // An explicit zero budget disables splitting and keeps one wave.
            ctx.stages.input_source_bytes += batch.iter().map(|f| f.size).sum::<u64>();
            let waves = split_byte_waves(&batch, self.batch_config.scan_batch_bytes);
            ctx.stages.process_waves += waves.len() as u64;
            // Governor escalation: each governor action halves the
            // effective processing concurrency for subsequent batches
            // (floor one) so a pressured run sheds in-flight file work;
            // recovery restores one level per batch once pressure clears.
            // The batch partition, storage cadence, and checkpoint scope
            // are untouched; only task parallelism changes.
            let mut scaled_options;
            let wave_options = if governor_shift > 0 {
                let shifts = governor_shift.min(MAX_GOVERNOR_SHIFT);
                let scaled = (options.max_concurrency >> shifts).max(1);
                if scaled < options.max_concurrency {
                    ctx.stages.governor_throttled_batches += 1;
                    scaled_options = options.clone();
                    scaled_options.max_concurrency = scaled;
                    &scaled_options
                } else {
                    options
                }
            } else {
                options
            };
            // Baseline for batch-level (infrastructure) errors: per-file
            // processing failures inside the waves must not abort the loop,
            // but a wave-level entity failure is captured against this mark
            // and stops the batch below.
            let errors_before_batch = ctx.errors.total();
            let mut batch_result = BatchResult::default();
            // Per-file state projections cover only the files that actually
            // produced results; failed files stay at their initial state so
            // a resume can retry them. Accumulated wave by wave as files land.
            let mut success_paths: Vec<PathBuf> = Vec::new();
            // Wave-level landing: the relation spool append, entity-row
            // commit, Parsing phase mark, summaries and export chunks all
            // commit per wave, so parsed files and grouping results release
            // at wave end instead of accumulating across the manifest
            // batch. Chunks still accumulate into the batch result for the
            // deferred vector/BM25 staging cadence below, and the
            // checkpoint batch boundary still advances only when the whole
            // batch completes. A wave whose entity commit fails stops the
            // batch with the boundary unadvanced; already-landed waves
            // replay idempotently on resume (entity upserts, spool rebuilt
            // per run, file checkpoint rows overwritten by path).
            let mut entity_store_ok = true;
            for (start, end) in waves {
                let wave_started = Instant::now();
                let mut wave_result = self
                    .process_batch_with_mode(
                        &batch[start..end],
                        batch_idx,
                        wave_options,
                        output_mode,
                        &recovered_parsed,
                        checkpoint_manager.clone(),
                        &operation_id,
                        ctx.file_indexer.retained_bytes(),
                    )
                    .await;
                ctx.stages.batch_process_ms += wave_started.elapsed().as_millis() as u64;

                let wave_parsed = std::mem::take(&mut wave_result.parsed_files);
                let wave_processing = std::mem::take(&mut wave_result.processing_results);
                let wave_succeeded: HashSet<&str> =
                    wave_parsed.iter().map(|pf| pf.path.as_str()).collect();
                let wave_success_paths: Vec<PathBuf> = batch[start..end]
                    .iter()
                    .map(|entry| entry.path.clone())
                    .filter(|path| wave_succeeded.contains(path.to_string_lossy().as_ref()))
                    .collect();
                success_paths.extend(wave_success_paths.iter().cloned());

                let spool_started = Instant::now();
                if let Some(spool) = ctx.relation_spool.as_mut() {
                    for parsed in &wave_parsed {
                        // Build-config files are injected later as synthetic
                        // `Module` nodes with `config -> dependency` edges.
                        // Their document-pipeline placeholder carries no
                        // entities and would create a duplicate spool entry
                        // that is later overwritten by path key, inflating
                        // replay counts. Skip them here and let
                        // `build_and_publish_relations` supply the single
                        // canonical entry.
                        let file_name = cce_types::path::file_name_str(&parsed.path);
                        if cce_types::path::is_build_config_name(file_name) {
                            continue;
                        }
                        let write_started = Instant::now();
                        spool.append(parsed).map_err(|error| {
                            OrchestratorError::index(
                                "relation_build_spool",
                                format!("Failed to store relation input: {error}"),
                            )
                        })?;
                        ctx.stages.relation_spool_write_ms +=
                            write_started.elapsed().as_millis() as u64;
                    }
                }
                ctx.stages.relation_spool_ms += spool_started.elapsed().as_millis() as u64;

                // Mark this wave's files as completing the Parsing phase.
                let wave_state_started = Instant::now();
                self.state_tracker
                    .mark_phase_complete(&wave_success_paths, IndexPhase::Parsing)
                    .await
                    .unwrap_or_else(|e| {
                        tracing::warn!(error = %e, "State tracking operation failed");
                    });
                ctx.stages.state_projection_ms += wave_state_started.elapsed().as_millis() as u64;

                // Entity rows commit per wave before any derived write of
                // this wave: vectors and BM25 resolve their entity links
                // from these rows, so continuing after an entity failure
                // only amplifies one fault into entity-mapping errors.
                let mut wave_entity_ok = true;
                let entity_started = Instant::now();
                if !wave_parsed.is_empty() {
                    ctx.stages.entity_store_calls += 1;
                    if let Err(error) = self.storage.store_parsed_files(&wave_parsed).await {
                        wave_entity_ok = false;
                        entity_store_ok = false;
                        tracing::error!(
                            error = %error,
                            batch = batch_num,
                            "Failed to persist ordinary entity generation; skipping vector/BM25 for this batch"
                        );
                        ctx.errors.push(format!(
                            "Entity storage failed for batch {}: {}",
                            batch_num, error
                        ));
                    }
                }
                ctx.stages.entity_store_ms += entity_started.elapsed().as_millis() as u64;

                if wave_entity_ok {
                    // Summaries and export spool land with the wave, while
                    // its parsed files are still resident. Skipped without
                    // an exporter and when this wave's entity rows did not
                    // commit: the batch stops below and a resume replays
                    // it, so spending LLM calls on summaries that cannot
                    // be linked yet only wastes budget.
                    let mut file_summary_map: HashMap<String, cce_parser::summary::FileSummary> =
                        HashMap::new();
                    if self.nl_exporter.is_some()
                        && options.store_summaries
                        && !wave_parsed.is_empty()
                    {
                        self.state_tracker
                            .mark_phase_complete(&wave_success_paths, IndexPhase::SummaryGenerating)
                            .await
                            .unwrap_or_else(|e| {
                                tracing::warn!(error = %e, "State tracking operation failed");
                            });

                        let summary_state_started = Instant::now();
                        for path in &wave_success_paths {
                            self.state_tracker
                                .update_module_state(
                                    path,
                                    ModuleType::Summary,
                                    ModuleUpdateState::Updating,
                                )
                                .await
                                .unwrap_or_else(|e| {
                                    tracing::warn!(error = %e, "State tracking operation failed");
                                });
                        }
                        ctx.stages.state_projection_ms +=
                            summary_state_started.elapsed().as_millis() as u64;

                        let summary_started = Instant::now();
                        let summaries: Vec<cce_parser::summary::FileSummary> =
                            if wave_processing.len() == wave_parsed.len() {
                                self.summary_generator
                                    .generate_batch_with_groups(&wave_parsed, &wave_processing)
                                    .await
                            } else {
                                self.summary_generator.generate_batch(&wave_parsed).await
                            };
                        ctx.stages.summary_ms += summary_started.elapsed().as_millis() as u64;

                        for (pf, summary) in wave_parsed.iter().zip(summaries.iter()) {
                            file_summary_map.insert(pf.path.clone(), summary.clone());
                        }

                        // Persist the generated summaries into the file
                        // checkpoints so a resumed run reuses them for the
                        // final NL document export instead of regenerating.
                        let summary_config_fingerprint = self
                            .summary_config
                            .as_ref()
                            .map(cce_export::config_fingerprint);
                        if let Some(cm) = &checkpoint_manager {
                            let entries: Vec<(
                                String,
                                cce_parser::summary::FileSummary,
                                Option<String>,
                            )> = wave_parsed
                                .iter()
                                .zip(summaries.iter())
                                .map(|(pf, summary)| {
                                    (
                                        pf.path.clone(),
                                        summary.clone(),
                                        crate::operation::checkpoint::plugin_fingerprint_for(
                                            pf.language,
                                        ),
                                    )
                                })
                                .collect();
                            crate::operation::checkpoint::persist_summaries_to_checkpoints(
                                cm,
                                &operation_id,
                                batch_idx as u32,
                                &entries,
                                summary_config_fingerprint,
                            )
                            .await
                            .map_err(OrchestratorError::Storage)?;
                        }

                        // A permanent model failure keeps the rule-based
                        // text (already in the export map above) but must
                        // not masquerade as a clean Summary success: those
                        // files dead-letter with zero retries so a resume
                        // re-picks them after the config/key is fixed.
                        // Transient fallbacks and clean generations mark
                        // success; degraded counting happens in the
                        // per-file loop.
                        let outcome_started = Instant::now();
                        for path in &wave_success_paths {
                            let outcome = file_summary_map
                                .get(path.to_string_lossy().as_ref())
                                .map(|s| s.outcome.clone());
                            match outcome {
                                Some(cce_parser::summary::SummaryOutcome::Failed {
                                    code,
                                    message,
                                }) => {
                                    let failure = TrackerFailure {
                                        message,
                                        code: Some(code),
                                        retryable: false,
                                    };
                                    self.state_tracker
                                        .mark_failed(path, ModuleType::Summary, failure)
                                        .await
                                        .unwrap_or_else(|e| {
                                            tracing::warn!(
                                                error = %e,
                                                "State tracking operation failed"
                                            );
                                        });
                                }
                                _ => {
                                    if matches!(
                                        outcome,
                                        Some(cce_parser::summary::SummaryOutcome::Fallback { .. })
                                    ) {
                                        ctx.total_degraded += 1;
                                    }
                                    self.state_tracker
                                        .mark_success(path, ModuleType::Summary)
                                        .await
                                        .unwrap_or_else(|e| {
                                            tracing::warn!(
                                                error = %e,
                                                "State tracking operation failed"
                                            );
                                        });
                                }
                            }
                        }
                        ctx.stages.state_projection_ms +=
                            outcome_started.elapsed().as_millis() as u64;
                    }

                    // Export chunks land with the wave; documents are
                    // exported once all batches complete and the relation
                    // index is finalized, so relation enhancement is active.
                    let export_spool_started = Instant::now();
                    if self.nl_exporter.is_some() {
                        let Some(spool) = ctx.export_spool.as_mut() else {
                            return Err(OrchestratorError::index(
                                "export_spool",
                                "export spool missing for batch chunk accumulation",
                            ));
                        };
                        let mut chunks_by_file: HashMap<String, Vec<_>> = HashMap::new();
                        for chunk in &wave_result.chunks {
                            chunks_by_file
                                .entry(chunk.metadata.file_path.clone())
                                .or_default()
                                .push(chunk);
                        }
                        for (file_path, chunks) in chunks_by_file {
                            let summary = file_summary_map.get(&file_path).cloned();
                            spool
                                .append(&file_path, &chunks, summary)
                                .map_err(|error| {
                                    OrchestratorError::index(
                                        "export_spool",
                                        format!(
                                            "Failed to spool export chunks for {file_path}: {error}"
                                        ),
                                    )
                                })?;
                        }
                    }
                    ctx.stages.export_spool_ms += export_spool_started.elapsed().as_millis() as u64;
                }

                // Parsed files and grouping results release here; chunks
                // and scalar counts fold into the batch accumulator.
                batch_result.merge(wave_result);
                if !wave_entity_ok {
                    break;
                }
            }
            ctx.errors.extend(batch_result.errors);
            ctx.total_skipped_permanent += batch_result.skipped_permanent.len();
            ctx.total_indexed += batch_result.success_count;
            ctx.total_failed += batch_result.failed_count;
            ctx.total_degraded += batch_result.degraded_files;
            ctx.total_entities += batch_result.entity_count;

            let progress_started = Instant::now();
            self.progress.set_total(ctx.total_files);
            ctx.stages.progress_ms += progress_started.elapsed().as_millis() as u64;
            if entity_store_ok {
                // Resolve only the ids this batch's chunks reference. The map
                // is replaced every batch instead of accumulating across the
                // whole project, while the lookup remains exact through the
                // durable `(path, source id)` index.
                let all_refs: Vec<_> = batch_result.chunks.iter().collect();
                source_entity_ids = self.storage.resolve_source_entity_ids(&all_refs).await?;
                source_entity_id_peak = source_entity_id_peak.max(source_entity_ids.len() as u64);
            } else {
                source_entity_ids.clear();
            }

            let mut vector_deferred = false;
            let mut bm25_deferred = false;
            if !batch_result.chunks.is_empty() && entity_store_ok {
                let mut embedding_store_ok = true;
                let mut bm25_store_ok = true;

                if options.store_vectors {
                    // Mark all files as updating Embedding module
                    let state_started = Instant::now();
                    for path in &success_paths {
                        self.state_tracker
                            .update_module_state(
                                path,
                                ModuleType::Embedding,
                                ModuleUpdateState::Updating,
                            )
                            .await
                            .unwrap_or_else(|e| {
                                tracing::warn!(error = %e, "State tracking operation failed");
                            });
                    }
                    ctx.stages.state_projection_ms += state_started.elapsed().as_millis() as u64;
                }
                if options.store_bm25 {
                    let state_started = Instant::now();
                    for path in &success_paths {
                        self.state_tracker
                            .update_module_state(
                                path,
                                ModuleType::Bm25,
                                ModuleUpdateState::Updating,
                            )
                            .await
                            .unwrap_or_else(|e| {
                                tracing::warn!(error = %e, "State tracking operation failed");
                            });
                    }
                    ctx.stages.state_projection_ms += state_started.elapsed().as_millis() as u64;
                }

                // Byte accounting runs on references before staging so the
                // manifest prices both paths and exact-duplicate bodies
                // without copying any chunk text.
                let measure = crate::index::storage_coordinator::mapping::measure_chunk_batch(
                    &batch_result.chunks,
                    &mut seen_body_hashes,
                );
                ctx.stages.chunk_emb_body_bytes += measure.emb_body_bytes;
                ctx.stages.chunk_bm25_body_bytes += measure.bm25_body_bytes;
                ctx.stages.chunk_shared_field_bytes += measure.shared_field_bytes;
                ctx.stages.chunk_duplicate_body_bytes += measure.duplicate_body_bytes;
                ctx.stages.chunk_duplicate_bodies += measure.duplicate_bodies;
                // Staging consumes reference views of the batch chunks:
                // the vector and fulltext stages filter by path internally,
                // so no deep clone of either path's texts is materialized
                // for the commit window (the staging-clone high-water mark
                // therefore stays at zero).
                let bm25_refs: Vec<_> = if options.store_bm25 {
                    batch_result
                        .chunks
                        .iter()
                        .filter(|c| c.path == cce_parser::ast_to_nl::chunker::ChunkPath::Bm25)
                        .collect()
                } else {
                    Vec::new()
                };
                let documents_before = staged_bm25.documents;

                // Vector and fulltext staging only share read-only inputs once
                // the entity-id map above is ready, so their waits overlap
                // here while marking, accounting and commit boundaries below
                // stay sequential in the historical order.
                let storage = &self.storage;
                let embedding_batch_size = self.batch_config.embedding_batch_size;
                let embedding_batch_delay_ms = self.batch_config.embedding_batch_delay_ms;
                let stage_overlap = self.batch_config.batch_stage_overlap;
                let vector_future = async {
                    let stage_started = Instant::now();
                    let result = if !options.store_vectors {
                        // Vector storage disabled for this run: chunk rows and
                        // entity mappings are still persisted (metadata only) so
                        // downstream incremental flows keep their identity
                        // guarantees across epochs. Bm25-only runs produce no
                        // Embedding-path chunks, so every chunk of the batch is
                        // persisted here.
                        let all_refs: Vec<_> = batch_result.chunks.iter().collect();
                        storage
                            .persist_chunks_without_vectors(&all_refs)
                            .await
                            .map(|_| 0usize)
                    } else if let Some(staged) = vector_staged.as_mut() {
                        storage
                            .stage_vectors_batched(
                                &batch_result.chunks,
                                embedding_batch_size,
                                embedding_batch_delay_ms,
                                Some(staged),
                                &source_entity_ids,
                            )
                            .await
                    } else {
                        storage
                            .store_vectors_batched(
                                &batch_result.chunks,
                                embedding_batch_size,
                                embedding_batch_delay_ms,
                            )
                            .await
                    };
                    (stage_started.elapsed(), result)
                };
                let bm25_future = async {
                    let stage_started = Instant::now();
                    let result = if !options.store_bm25 {
                        Ok(StagedBm25Write::default())
                    } else {
                        storage
                            .stage_bm25(&bm25_refs, 100, &source_entity_ids)
                            .await
                    };
                    (stage_started.elapsed(), result)
                };
                let ((vector_elapsed, vector_result), (bm25_elapsed, bm25_result)) =
                    if stage_overlap {
                        tokio::join!(vector_future, bm25_future)
                    } else {
                        (vector_future.await, bm25_future.await)
                    };
                if options.store_vectors {
                    ctx.stages.vector_store_ms += vector_elapsed.as_millis() as u64;
                    ctx.stages.vector_store_calls += 1;
                }
                if options.store_bm25 {
                    ctx.stages.bm25_store_ms += bm25_elapsed.as_millis() as u64;
                    ctx.stages.bm25_store_calls += 1;
                }

                if options.store_vectors {
                    // Vector staging ran in the shared join above; the
                    // historical application below is unchanged.
                    match vector_result {
                        Ok(stored) => {
                            ctx.total_vectors += stored;
                            vector_deferred = vector_staged
                                .as_ref()
                                .is_some_and(|staged| !staged.is_empty());
                            if vector_deferred {
                                pending_vector_paths.extend(success_paths.iter().cloned());
                            } else {
                                let state_started = Instant::now();
                                for path in &success_paths {
                                    self.state_tracker
                                        .mark_success(path, ModuleType::Embedding)
                                        .await
                                        .unwrap_or_else(|e| {
                                            tracing::warn!(error = %e, "State tracking operation failed");
                                        });
                                }
                                ctx.stages.state_projection_ms +=
                                    state_started.elapsed().as_millis() as u64;
                            }
                        }
                        Err(e) => {
                            embedding_store_ok = false;
                            ctx.circuit_open |= e.is_circuit_open();
                            tracing::error!(error = %e, "Failed to store vectors for batch {}", batch_num);
                            ctx.errors.push(format!(
                                "Vector storage failed for batch {}: {}",
                                batch_num, e
                            ));
                            let failure = e.as_module_failure();
                            let state_started = Instant::now();
                            for path in &success_paths {
                                self.state_tracker
                                    .mark_failed(path, ModuleType::Embedding, failure.clone())
                                    .await
                                    .unwrap_or_else(|e| {
                                        tracing::warn!(error = %e, "State tracking operation failed");
                                    });
                            }
                            ctx.stages.state_projection_ms +=
                                state_started.elapsed().as_millis() as u64;
                        }
                    }
                    if let Some(staged) = vector_staged.as_ref() {
                        ctx.stages.vector_pending_points_max = ctx
                            .stages
                            .vector_pending_points_max
                            .max(staged.pending_points() as u64);
                    }
                    // Bounded staged-vector queue: when the configured
                    // point bound is reached, force the same deferred
                    // commit the BM25 cadence triggers so a vector-dense
                    // batch cannot grow the queue for the whole manifest
                    // batch. Zero bound disables the trigger (default).
                    let vector_commit_due = self.batch_config.vector_commit_points > 0
                        && vector_staged.as_ref().is_some_and(|staged| {
                            staged.pending_points() as u64 >= self.batch_config.vector_commit_points
                        });
                    if vector_commit_due
                        && let Err(e) = self
                            .commit_deferred_writes(
                                ctx,
                                &checkpoint_manager,
                                &operation_id,
                                vector_staged.as_mut(),
                                &mut staged_bm25,
                                &mut pending_batches,
                                &mut pending_vector_paths,
                                &mut pending_bm25_paths,
                                &mut pending_completed_paths,
                                Some(batch_idx),
                            )
                            .await
                    {
                        ctx.errors
                            .push(format!("Deferred vector commit failed: {e}"));
                        ctx.all_batches_completed = false;
                        break;
                    }
                    if vector_commit_due {
                        ctx.stages.vector_forced_commits += 1;
                    }
                } else {
                    match vector_result {
                        Ok(_) => {}
                        Err(e) => {
                            embedding_store_ok = false;
                            tracing::error!(
                                error = %e,
                                "Failed to persist chunk metadata for batch {}",
                                batch_num
                            );
                            ctx.errors.push(format!(
                                "Chunk metadata persistence failed for batch {}: {}",
                                batch_num, e
                            ));
                        }
                    }
                }

                if options.store_bm25 {
                    // BM25 staging ran in the shared join above.
                    match bm25_result {
                        Ok(staged) => {
                            staged_bm25.merge(staged);
                            bm25_deferred = staged_bm25.documents > documents_before;
                            if bm25_deferred {
                                pending_bm25_paths.extend(success_paths.iter().cloned());
                            } else {
                                let state_started = Instant::now();
                                for path in &success_paths {
                                    self.state_tracker
                                        .mark_success(path, ModuleType::Bm25)
                                        .await
                                        .unwrap_or_else(|e| {
                                            tracing::warn!(error = %e, "State tracking operation failed");
                                        });
                                }
                                ctx.stages.state_projection_ms +=
                                    state_started.elapsed().as_millis() as u64;
                            }
                        }
                        Err(e) => {
                            bm25_store_ok = false;
                            tracing::error!(error = %e, "Failed to stage BM25 for batch {}", batch_num);
                            ctx.errors.push(format!(
                                "BM25 storage failed for batch {}: {}",
                                batch_num, e
                            ));
                            let failure = e.as_module_failure();
                            let state_started = Instant::now();
                            for path in &success_paths {
                                self.state_tracker
                                    .mark_failed(path, ModuleType::Bm25, failure.clone())
                                    .await
                                    .unwrap_or_else(|e| {
                                        tracing::warn!(error = %e, "State tracking operation failed");
                                    });
                            }
                            ctx.stages.state_projection_ms +=
                                state_started.elapsed().as_millis() as u64;
                        }
                    }
                    ctx.stages.bm25_pending_documents_max = ctx
                        .stages
                        .bm25_pending_documents_max
                        .max(staged_bm25.documents as u64);
                    let staged_bytes = staged_bm25
                        .chunk_records
                        .iter()
                        .map(|record| record.content.len() as u64)
                        .sum::<u64>();
                    ctx.stages.bm25_staged_bytes_max =
                        ctx.stages.bm25_staged_bytes_max.max(staged_bytes);
                    if staged_bm25.documents >= self.batch_config.bm25_commit_documents
                        && let Err(e) = self
                            .commit_deferred_writes(
                                ctx,
                                &checkpoint_manager,
                                &operation_id,
                                vector_staged.as_mut(),
                                &mut staged_bm25,
                                &mut pending_batches,
                                &mut pending_vector_paths,
                                &mut pending_bm25_paths,
                                &mut pending_completed_paths,
                                Some(batch_idx),
                            )
                            .await
                    {
                        ctx.errors.push(format!("Deferred BM25 commit failed: {e}"));
                        ctx.all_batches_completed = false;
                        break;
                    }
                    if bm25_deferred && staged_bm25.is_empty() {
                        bm25_deferred = false;
                    }
                }

                if (vector_deferred || bm25_deferred) && pending_batches.last() != Some(&batch_idx)
                {
                    pending_batches.push(batch_idx);
                }

                // The Embedding phase is only complete once every attempted
                // store of the batch actually succeeded: marking it after a
                // storage failure would let a resume trust a phase whose
                // data was lost.
                if embedding_store_ok && bm25_store_ok {
                    if vector_deferred || bm25_deferred {
                        pending_completed_paths.extend(success_paths.iter().cloned());
                    } else {
                        let state_started = Instant::now();
                        self.state_tracker
                            .mark_phase_complete(&success_paths, IndexPhase::Embedding)
                            .await
                            .unwrap_or_else(|e| {
                                tracing::warn!(error = %e, "State tracking operation failed");
                            });
                        ctx.stages.state_projection_ms +=
                            state_started.elapsed().as_millis() as u64;
                    }
                }

                // Checkpoint progress is now tracked by CheckpointManager
                // after file processing completion
            }
            // Relation resolution needs the complete project symbol set. The
            // final build below consumes the retained parsed inputs, so avoid
            // building provisional per-batch graphs that are discarded.
            // relation phase completion/success is NOT marked here — the
            // relation graph is only built after every batch finishes
            // (`build_and_publish_relations`), and state must reflect the
            // build result, not its anticipation.

            // Mark phase as Completed once this batch's vector and fulltext
            // writes are durable; deferred batches carry the marker to their
            // aggregation commit boundary.
            let state_started = Instant::now();
            if vector_deferred || bm25_deferred || !pending_completed_paths.is_empty() {
                pending_completed_paths.extend(success_paths.iter().cloned());
            } else {
                self.state_tracker
                    .mark_phase_complete(&success_paths, IndexPhase::Completed)
                    .await
                    .unwrap_or_else(|e| {
                        tracing::warn!(error = %e, "State tracking operation failed");
                    });
            }
            ctx.stages.state_projection_ms += state_started.elapsed().as_millis() as u64;

            match classify_batch_action(
                ctx.errors.total() - errors_before_batch,
                batch_result.failed_count,
            ) {
                BatchAction::Stop => {
                    // Batch-level infrastructure failure (entity/vector/BM25/
                    // summary storage): every remaining batch would pile up the
                    // same error, so stop and stay resumable. Earlier staged
                    // data may still be committed, but the batch boundary must
                    // not move past the failed batch.
                    if !pending_batches.is_empty()
                        && let Err(e) = self
                            .commit_deferred_writes(
                                ctx,
                                &checkpoint_manager,
                                &operation_id,
                                vector_staged.as_mut(),
                                &mut staged_bm25,
                                &mut pending_batches,
                                &mut pending_vector_paths,
                                &mut pending_bm25_paths,
                                &mut pending_completed_paths,
                                None,
                            )
                            .await
                    {
                        ctx.errors
                            .push(format!("Deferred write commit failed: {e}"));
                    }
                    ctx.all_batches_completed = false;
                    tracing::warn!(
                        batch = batch_num,
                        "Batch failed; checkpoint remains at the previous completed boundary"
                    );
                    break;
                }
                BatchAction::Continue => {
                    // File-level failures only affect their own files: later
                    // batches still make progress. The batch boundary is not
                    // advanced here, and failed files have no file-level
                    // checkpoint record, so a resume re-enters this batch and
                    // retries them.
                    if !pending_batches.is_empty()
                        && let Err(e) = self
                            .commit_deferred_writes(
                                ctx,
                                &checkpoint_manager,
                                &operation_id,
                                vector_staged.as_mut(),
                                &mut staged_bm25,
                                &mut pending_batches,
                                &mut pending_vector_paths,
                                &mut pending_bm25_paths,
                                &mut pending_completed_paths,
                                None,
                            )
                            .await
                    {
                        ctx.errors
                            .push(format!("Deferred write commit failed: {e}"));
                    }
                    ctx.all_batches_completed = false;
                    tracing::warn!(
                        batch = batch_num,
                        failed = batch_result.failed_count,
                        "Files failed in batch; continuing remaining batches without advancing the checkpoint boundary"
                    );
                    continue;
                }
                BatchAction::Proceed => {}
            }

            // Persist batch checkpoint progress. While derived writes are
            // staged, the boundary stays at the last committed batch.
            let checkpoint_started = Instant::now();
            if pending_batches.is_empty()
                && let Some(cm) = checkpoint_manager.as_ref()
                && let Err(e) = cm
                    .update_current_batch_index(&operation_id, batch_idx as u32 + 1)
                    .await
            {
                tracing::error!(
                    error = %e,
                    "Failed to update batch checkpoint index for batch {}",
                    batch_num
                );
                ctx.errors.push(format!(
                    "Failed to persist checkpoint for batch {}: {}",
                    batch_idx, e
                ));
                ctx.all_batches_completed = false;
                break;
            }
            ctx.stages.checkpoint_ms += checkpoint_started.elapsed().as_millis() as u64;

            // Sample the pre-trim resident set for the batch watermark before
            // reclamation runs, so the reported peak reflects the pressure
            // the batch actually reached rather than the post-trim floor.
            ctx.stages.rss_peak_batch_kb = ctx
                .stages
                .rss_peak_batch_kb
                .max(cce_utils::rss_kb().unwrap_or(0));

            // Batch-gap reclamation: the shared helper samples resident
            // memory once and performs at most one trim. Thresholds apply to
            // the anonymous (heap) resident set; the governor ceiling takes
            // precedence because it also throttles concurrency for
            // subsequent batches, while the conditional trim handles
            // lower-pressure arena retention.
            let action = cce_utils::trim_allocator_if_rss_above(
                self.batch_config.rss_ceiling_kb,
                self.batch_config.arena_trim_rss_threshold_kb,
            );
            match action {
                cce_utils::AllocatorTrimAction::Governor { rss_kb, heap_kb } => {
                    tracing::warn!(
                        rss_kb,
                        heap_kb,
                        ceiling_kb = self.batch_config.rss_ceiling_kb,
                        "heap RSS above governor ceiling at batch gap; reclaimed and reducing concurrency"
                    );
                    ctx.stages.rss_governor_actions += 1;
                }
                cce_utils::AllocatorTrimAction::Trimmed { .. } => {
                    ctx.stages.arena_trim_count += 1;
                }
                cce_utils::AllocatorTrimAction::None => {}
            }
            governor_shift = governor_shift_after_action(governor_shift, action);
        }

        if !pending_batches.is_empty()
            && let Err(e) = self
                .commit_deferred_writes(
                    ctx,
                    &checkpoint_manager,
                    &operation_id,
                    vector_staged.as_mut(),
                    &mut staged_bm25,
                    &mut pending_batches,
                    &mut pending_vector_paths,
                    &mut pending_bm25_paths,
                    &mut pending_completed_paths,
                    ctx.total_batches.checked_sub(1),
                )
                .await
        {
            ctx.errors
                .push(format!("Final deferred write commit failed: {e}"));
            ctx.all_batches_completed = false;
        }
        if let Err(e) = self.storage.finish_fulltext_writes().await {
            ctx.errors.push(format!("BM25 merge drain failed: {e}"));
        }

        let state_started = Instant::now();
        self.state_tracker.flush_deferred_persistence().await;
        ctx.stages.state_projection_ms += state_started.elapsed().as_millis() as u64;

        ctx.stages.entity_id_map_entries = source_entity_id_peak;
        ctx.stages.entity_id_map_estimated_bytes =
            ctx.stages.entity_id_map_entries.saturating_mul(128);

        let (cache_emb_bytes, cache_bm25_bytes) =
            self.file_processor.chunk_cache_bytes_by_path().await;
        ctx.stages.chunk_cache_emb_bytes = cache_emb_bytes;
        ctx.stages.chunk_cache_bm25_bytes = cache_bm25_bytes;
        if ctx.stages.chunk_emb_body_bytes + ctx.stages.chunk_bm25_body_bytes > 0 {
            let total = ctx.stages.chunk_emb_body_bytes + ctx.stages.chunk_bm25_body_bytes;
            let duplicate_ratio = ctx.stages.chunk_duplicate_body_bytes as f64 / total as f64;
            tracing::info!(
                duplicate_body_bytes = ctx.stages.chunk_duplicate_body_bytes,
                duplicate_bodies = ctx.stages.chunk_duplicate_bodies,
                duplicate_ratio,
                "chunk body duplication measured for run manifest"
            );
        }

        let timed_ms = ctx.stages.batch_process_ms
            + ctx.stages.batch_setup_ms
            + ctx.stages.entity_store_ms
            + ctx.stages.vector_store_ms
            + ctx.stages.bm25_store_ms
            + ctx.stages.summary_ms
            + ctx.stages.relation_spool_ms
            + ctx.stages.export_spool_ms
            + ctx.stages.state_projection_ms
            + ctx.stages.checkpoint_ms
            + ctx.stages.progress_ms
            + ctx.stages.batch_dispatch_ms
            + ctx.stages.write_commit_ms;
        let loop_ms = batch_loop_started.elapsed().as_millis() as u64;
        ctx.stages.batch_overhead_ms = loop_ms.saturating_sub(timed_ms);

        Ok(())
    }
}

/// Maximum concurrency-reduction levels; each level halves concurrency.
const MAX_GOVERNOR_SHIFT: u32 = 32;

/// Update the governor's concurrency-reduction level from one gap action.
///
/// A governor hit escalates one level (saturating at the shift cap), a
/// conditional trim keeps the current level, and an action of `None` means
/// anonymous resident pressure fell below both thresholds, so one level is
/// restored for subsequent batches.
fn governor_shift_after_action(current: u32, action: cce_utils::AllocatorTrimAction) -> u32 {
    match action {
        cce_utils::AllocatorTrimAction::Governor { .. } => (current + 1).min(MAX_GOVERNOR_SHIFT),
        cce_utils::AllocatorTrimAction::Trimmed { .. } => current,
        cce_utils::AllocatorTrimAction::None => current.saturating_sub(1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn governor_escalates_and_recovers_symmetrically() {
        let governor = cce_utils::AllocatorTrimAction::Governor {
            rss_kb: 100,
            heap_kb: 100,
        };
        let trimmed = cce_utils::AllocatorTrimAction::Trimmed {
            rss_kb: 100,
            heap_kb: 100,
        };
        assert_eq!(governor_shift_after_action(0, governor), 1);
        assert_eq!(governor_shift_after_action(1, governor), 2);
        // Trimmed sits between the two thresholds: hold the current level.
        assert_eq!(governor_shift_after_action(2, trimmed), 2);
        // Pressure cleared: recover one level per gap.
        assert_eq!(
            governor_shift_after_action(2, cce_utils::AllocatorTrimAction::None),
            1
        );
        assert_eq!(
            governor_shift_after_action(1, cce_utils::AllocatorTrimAction::None),
            0
        );
        assert_eq!(
            governor_shift_after_action(0, cce_utils::AllocatorTrimAction::None),
            0
        );
    }

    #[test]
    fn governor_shift_saturates_at_cap() {
        let governor = cce_utils::AllocatorTrimAction::Governor {
            rss_kb: 100,
            heap_kb: 100,
        };
        assert_eq!(
            governor_shift_after_action(MAX_GOVERNOR_SHIFT, governor),
            MAX_GOVERNOR_SHIFT
        );
    }
}
