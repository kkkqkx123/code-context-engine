//! Per-batch processing.

use std::collections::HashMap;
use std::sync::Arc;

use crate::CheckpointManager;
use cce_scanner::{FileEntry, RetainedBytes};
use cce_types::error::ParseError;
use cce_types::{OutputMode, ParsedFile};

use super::super::IndexOrchestrator;
use super::super::checkpoint::persist_parsed_checkpoint;
use crate::error::OrchestratorError;

use crate::index::options::IndexOptions;
use crate::index::orchestrator::batch::result::BatchResult;
use crate::index_state::ModuleType;

impl IndexOrchestrator {
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn process_batch_with_mode(
        &mut self,
        batch: &[FileEntry],
        batch_idx: usize,
        options: &IndexOptions,
        output_mode: OutputMode,
        recovered_parsed: &HashMap<String, ParsedFile>,
        checkpoint_manager: Option<Arc<CheckpointManager>>,
        operation_id: &str,
        retained_bytes: &Arc<RetainedBytes>,
    ) -> BatchResult {
        let mut batch_result = BatchResult::default();
        let _batch_num = batch_idx + 1;

        // Process files concurrently using futures with bounded concurrency.
        // The semaphore is acquired INSIDE each spawned task, so at most
        // `max_concurrency` tasks execute file work at any moment. Previously
        // every file in the batch was spawned and ran immediately, and the
        // chunked await below only serialized result collection — memory/handle
        // peaks scaled with the batch size, not concurrency.
        let max_concurrency = options.max_concurrency.min(batch.len()).max(1);
        let semaphore = Arc::new(tokio::sync::Semaphore::new(max_concurrency));

        // Create futures for all files
        let progress = self.progress.clone();
        let mut join_handles = Vec::with_capacity(batch.len());
        for file_entry in batch.iter() {
            let path_str = file_entry.path.to_string_lossy().to_string();

            // Clone necessary data for the async task
            let file_entry_clone = file_entry.clone();
            let mut processor = self.file_processor.clone();
            let recovered = recovered_parsed.get(&path_str).cloned();
            let file_checkpoint_manager = checkpoint_manager.clone();
            let file_operation_id = operation_id.to_string();
            let file_progress = progress.clone();
            let file_retained = Arc::clone(retained_bytes);
            let file_semaphore = semaphore.clone();
            let handle_path = path_str.clone();

            let handle = tokio::spawn(async move {
                // The semaphore is never closed in this scope; acquisition can
                // only fail after the orchestrator is dropped, in which case
                // surfacing an error is correct.
                let _permit = match file_semaphore.acquire_owned().await {
                    Ok(permit) => permit,
                    Err(_) => {
                        return Err((
                            path_str.clone(),
                            OrchestratorError::index(
                                "batch_concurrency",
                                "concurrency semaphore closed during batch processing",
                            ),
                        ));
                    }
                };
                file_progress.increment_scanned();
                file_progress.set_current_file(&file_entry_clone.path);

                let result = async {
                    let mut content_lossy = false;
                    // Entries without a scan-phase content hash are oversized
                    // files skipped by the scanner: fail fast with a distinct
                    // permanent reason instead of reading the full content
                    // only to report a misleading missing-language error.
                    if recovered.is_none() && file_entry_clone.content_hash.is_none() {
                        return Err((
                            path_str.clone(),
                            OrchestratorError::Parse(ParseError::unsupported_language(
                                format!(
                                    "skipped oversized file without content hash: {path_str} (size {} bytes)",
                                    file_entry_clone.size
                                ),
                            )),
                        ));
                    }
                    let process_result = if let Some(parsed) = recovered {
                        let content_route = cce_types::ContentRoute::detect_from_path(&path_str);
                        processor
                            .process_parsed_file_complete(&parsed, content_route, output_mode)
                            .await
                            .map_err(|error| (path_str.clone(), error))?
                    } else {
                        // Fresh files run the read on the workers and the
                        // CPU-bound parse/group/convert/chunk stage on the
                        // blocking pool, so CPU-heavy batches cannot starve
                        // progress reporting, checkpoints and storage IO.
                        let (complete, lossy) = processor
                            .process_entry_blocking_with_retained(
                                file_entry_clone.clone(),
                                output_mode,
                                Some(file_retained),
                            )
                            .await
                            .map_err(|error| (path_str.clone(), error))?;
                        content_lossy = lossy;
                        complete
                    };

                    persist_parsed_checkpoint(
                        &file_checkpoint_manager,
                        &file_operation_id,
                        batch_idx as u32,
                        &file_entry_clone,
                        &process_result.parsed_file,
                    )
                    .await
                    .map_err(|error| (path_str.clone(), error))?;

                    Ok((process_result, content_lossy))
                }
                .await;

                match result {
                    Ok(complete) => {
                        file_progress.increment_processed();
                        file_progress.clear_current_file();
                        Ok(complete)
                    }
                    Err(e) => {
                        file_progress.increment_error();
                        file_progress.clear_current_file();
                        Err(e)
                    }
                }
            });
            join_handles.push((handle_path, handle));
        }

        // Await all handles; the semaphore already bounds concurrent work.
        let mut completed_handles = Vec::with_capacity(join_handles.len());
        for (path, handle) in join_handles {
            match handle.await {
                Ok(result) => completed_handles.push(result),
                // A JoinError means the task panicked or was cancelled: keep
                // the file identity so the failure is attributable.
                Err(e) => completed_handles.push(Err((
                    path,
                    OrchestratorError::index("file_task_join", e.to_string()),
                ))),
            }
        }

        // Process completed results
        for result in completed_handles {
            match result {
                Ok((process_result, content_lossy)) => {
                    // Move (not clone) the per-file artifacts into the batch
                    // result: ParsedFile and ProcessingResult are the two
                    // heaviest values in the batch and were previously
                    // deep-cloned here.
                    let crate::index::file_processor::CompleteFileProcessResult {
                        parsed_file: pf_owned,
                        chunks: file_chunks,
                        processing_result: pr_owned,
                        vocabulary,
                        template_truncations,
                        dropped_blank_segments,
                        document_degraded,
                        has_syntax_errors,
                        syntax_diagnostic_tag,
                        ..
                    } = process_result;
                    let pf = &pf_owned;
                    batch_result.entity_count += pf.entities.len();
                    let truncated_chunks = file_chunks.iter().filter(|c| c.truncated).count();
                    if let Some(metrics) = &self.quality_metrics {
                        metrics.record_vocabulary(vocabulary.injected, vocabulary.truncated);
                        metrics.record_template_truncations(
                            template_truncations.member_names,
                            template_truncations.member_types,
                            template_truncations.method_signatures,
                            template_truncations.file_doc_tokens,
                            template_truncations.keywords,
                        );
                        if let Some(pr) = &pr_owned {
                            metrics.record_grouper_drops(
                                pr.stats.dropped_low_value_entities,
                                pr.stats.dropped_local_variables,
                                pr.stats.dropped_owned_ctor_dtor,
                                pr.stats.dropped_import_only_groups,
                            );
                        }
                    }
                    if let Some(pr) = pr_owned {
                        batch_result.processing_results.push(pr);
                    }
                    let produced_chunks = !file_chunks.is_empty();
                    batch_result.chunks.extend(file_chunks);
                    batch_result.success_count += 1;
                    // A file counts as degraded when its indexed text was
                    // lossily decoded or it produced neither entities nor
                    // chunks: the run "succeeded" but the content is missing
                    // or corrupted, which must be visible in the result.
                    if content_lossy {
                        tracing::warn!(
                            file = %pf.path,
                            "Indexed content contains U+FFFD replacement characters (lossy encoding detection)"
                        );
                        batch_result.degraded_files += 1;
                    } else if pf.entities.is_empty() && !produced_chunks {
                        tracing::warn!(
                            file = %pf.path,
                            "File indexed successfully but produced zero entities and zero chunks"
                        );
                        if let Some(metrics) = &self.quality_metrics {
                            metrics.record_empty_file();
                        }
                        batch_result.degraded_files += 1;
                    } else if dropped_blank_segments > 0 {
                        tracing::warn!(
                            file = %pf.path,
                            dropped = dropped_blank_segments,
                            "Chunker dropped blank segments; indexed content is incomplete"
                        );
                        batch_result.degraded_files += 1;
                    } else if document_degraded {
                        tracing::warn!(
                            file = %pf.path,
                            "Structured document degraded to plain text; indexed content is incomplete"
                        );
                        batch_result.degraded_files += 1;
                    } else if has_syntax_errors {
                        tracing::warn!(
                            file = %pf.path,
                            syntax_tag = ?syntax_diagnostic_tag,
                            "Parsed with syntax errors; entities inside error regions may be missing"
                        );
                        batch_result.degraded_files += 1;
                    } else if truncated_chunks > 0 {
                        tracing::warn!(
                            file = %pf.path,
                            truncated = truncated_chunks,
                            "Chunker truncated oversized chunks at the hard limit; indexed content is incomplete"
                        );
                        if let Some(metrics) = &self.quality_metrics {
                            metrics.record_truncated_file();
                        }
                        batch_result.degraded_files += 1;
                    }
                    batch_result.parsed_files.push(pf_owned);
                }
                Err((path_str, error)) => {
                    let failure = error.as_module_failure();
                    // Mirror the file-level outcome into the shared state
                    // tracker so full-index failures feed the same retry and
                    // dead-letter reporting as hot updates: transient
                    // failures stay retryable, permanent ones dead-letter
                    // immediately with zero retries.
                    let file_path = std::path::Path::new(&path_str);
                    for module in ModuleType::all() {
                        self.state_tracker
                            .mark_failed(file_path, module, failure.clone())
                            .await
                            .unwrap_or_else(|e| {
                                tracing::warn!(error = %e, "State tracking operation failed");
                            });
                    }
                    if failure.retryable {
                        batch_result
                            .errors
                            .push(format!("Failed to process {}: {}", path_str, error));
                        batch_result.failed_files.push(path_str);
                        batch_result.failed_count += 1;
                    } else {
                        // Deterministic failure (unsupported language, drifted
                        // content, undecodable bytes): retrying it on every
                        // resume would loop forever, so it is recorded as a
                        // permanent skip instead of a retryable failure.
                        tracing::warn!(
                            file = %path_str,
                            error = %error,
                            "File failed permanently; skipped and not retried on resume"
                        );
                        batch_result.skipped_permanent.push(path_str);
                    }
                }
            }
        }

        batch_result
    }
}
