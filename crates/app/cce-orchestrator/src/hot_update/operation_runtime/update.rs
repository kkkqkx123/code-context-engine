//! Batch update entry.

use super::*;
use std::path::PathBuf;

use super::super::change::{BatchChangeResult, FileChange, FileChangeType};
use super::super::error::Result;

impl HotUpdateOperationRuntime {
    /// Perform a hot update (scan-based fallback when no watch events pending).
    pub async fn update(&self) -> Result<BatchChangeResult> {
        let start = std::time::Instant::now();
        let mut result = BatchChangeResult::new();

        // Scan the cache to detect added/modified/removed files.
        let cache_result = self.scan_and_detect_changes().await?;

        if !cache_result.has_changes() {
            tracing::trace!("No file changes detected");

            // Record metrics even when no changes
            if let Some(metrics) = &self.metrics {
                let latency_ms = start.elapsed().as_secs_f64() * 1000.0;
                metrics.record_update(latency_ms, 0, 0, 0, 0);
            }

            return Ok(result);
        }

        tracing::trace!(
            added = cache_result.added.len(),
            modified = cache_result.modified.len(),
            removed = cache_result.removed.len(),
            "Detected file changes"
        );

        // Record removed files as deletions.
        for path in &cache_result.removed {
            result.add_file_change(FileChange::new(
                path.clone(),
                FileChangeType::Deleted,
                String::new(),
                0,
                chrono::Utc::now(),
            ));
        }

        // Parse the added and modified files in parallel. One shared seed
        // base is split into per-file intervals inside the processor, so
        // groups produced for different files never collide without
        // sharing a counter across tasks. Attribution paths stay aligned
        // with the parse inputs so failures map to the same paths as the
        // historical sequential loop.
        let changed_paths: Vec<_> = cache_result
            .added
            .iter()
            .chain(cache_result.modified.iter())
            .cloned()
            .collect();

        let file_processor = self.new_file_processor().await;
        let mut parse_inputs = Vec::with_capacity(changed_paths.len());
        let mut report_paths = Vec::with_capacity(changed_paths.len());
        for path in changed_paths {
            // Skip non-text files (e.g., binary, images) silently
            if !cce_utils::file::is_text_file(&path) {
                continue;
            }

            let change_type = if cache_result.added.contains(&path) {
                FileChangeType::Added
            } else {
                FileChangeType::Modified
            };

            let parse_path = path.to_string_lossy().into_owned();
            let read_path = self.resolve_scan_path(&path);
            report_paths.push(path);
            parse_inputs.push((read_path, parse_path, change_type));
        }
        for (report, outcome) in report_paths.into_iter().zip(
            file_processor
                .process_files_parallel(&parse_inputs, &self.metadata_store, self.project_id)
                .await,
        ) {
            match outcome {
                Ok(parse_result) => {
                    result.add_parse_result(parse_result);
                }
                Err(e) => {
                    tracing::error!(path = %report.display(), error = %e, "Failed to process file");
                    result.add_failed(report, e.to_string());
                }
            }
        }

        let processed_count = result.processed_count();
        let failed_count = result.failed_count();
        let files_changed =
            cache_result.added.len() + cache_result.modified.len() + cache_result.removed.len();

        tracing::trace!(
            processed = processed_count,
            failed = failed_count,
            "Hot update completed"
        );

        // Record metrics if enabled
        if let Some(metrics) = &self.metrics {
            let latency_ms = start.elapsed().as_secs_f64() * 1000.0;
            metrics.record_update(latency_ms, files_changed, processed_count, failed_count, 0);
        }

        Ok(result)
    }

    /// Process accumulated watch event paths into a BatchChangeResult.
    ///
    /// Deletions are recorded inline; content changes share one parallel
    /// parse batch so a burst of watch events does not serialize parsing.
    pub(crate) async fn process_watch_paths(
        &self,
        pending: &[(PathBuf, bool)],
    ) -> Result<BatchChangeResult> {
        let mut result = BatchChangeResult::new();
        let file_processor = self.new_file_processor().await;
        let mut parse_inputs = Vec::new();
        let mut report_paths = Vec::new();

        for (path, is_deletion) in pending {
            if *is_deletion {
                // Deletions are recorded with the project-relative path, the
                // same keying used by parse results and the `files` table.
                // Storage removal (`register_deleted_file`,
                // `commit_file_hashes`) matches rows on this exact string; an
                // absolute path would silently miss and leave the deleted
                // file behind in the next generation.
                let delete_path = self.relativize_scan_path(path);
                result.add_file_change(FileChange::new(
                    delete_path,
                    FileChangeType::Deleted,
                    String::new(),
                    0,
                    chrono::Utc::now(),
                ));
            } else {
                if !cce_utils::file::is_text_file(path) {
                    continue;
                }
                let parse_path = self.relativize_scan_path(path);
                report_paths.push(path.clone());
                parse_inputs.push((
                    path.clone(),
                    parse_path.to_string_lossy().into_owned(),
                    FileChangeType::Modified,
                ));
            }
        }
        for (report, outcome) in report_paths.into_iter().zip(
            file_processor
                .process_files_parallel(&parse_inputs, &self.metadata_store, self.project_id)
                .await,
        ) {
            match outcome {
                Ok(parse_result) => result.add_parse_result(parse_result),
                Err(e) => {
                    tracing::error!(path = %report.display(), error = %e, "Failed to process watch event file");
                    result.add_failed(report, e.to_string());
                }
            }
        }

        Ok(result)
    }
}
