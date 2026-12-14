//! Affected rebuild for config.

use super::state::RelationUpdateProcessor;
use std::path::Path;

use crate::hot_update::BatchChangeResult;
use crate::hot_update::error::{HotUpdateError, Result};

use cce_codegraph::BuildConfigParser;

impl RelationUpdateProcessor {
    /// Rebuild the relation index for the files affected by a configuration
    /// change and publish a new candidate epoch.
    ///
    /// The candidate lifecycle (begin/activate/fail) is NOT owned here: the
    /// operation pipeline drives it through `prepare_operation` /
    /// `commit_operation` / `abort_operation` for `OperationType::ConfigChange`
    /// operations, while the standalone `on_config_change` trait callback
    /// wraps this method in its own candidate lifecycle for direct callers.
    ///
    /// Configuration changes may alter which files belong to the project and
    /// how they are grouped; the resulting graph can differ arbitrarily from
    /// the previous one. This is a COLD path: it is acceptable for it to
    /// re-materialize the whole relation index (O(project)), in contrast to
    /// the file-change hot path which stays O(sparse) via the delta chain.
    pub(crate) async fn rebuild_affected_for_config(
        &self,
        config_path: &Path,
        project_root: &Path,
        operation_id: &str,
    ) -> Result<usize> {
        if !Self::is_relevant_config(config_path) {
            tracing::debug!(
                "Config file {} is not relevant for relation processor",
                config_path.display()
            );
            return Ok(0);
        }

        tracing::info!(
            "Handling configuration change for relation processor: {}",
            config_path.display()
        );

        // Step 1: Snapshot old package set before reload (offloaded to
        // blocking pool so the async executor is not stalled). A failure
        // here means we cannot compute a correct diff; reject the candidate
        // and require a full rebuild instead of silently guessing.
        let mut old_parser = BuildConfigParser::new();
        old_parser
            .scan_project_async(project_root.to_path_buf(), self.manifest_scan_depth)
            .await
            .map_err(|e| {
                self.record_config_scan_failure();
                HotUpdateError::relation(format!(
                    "Failed to scan old project state for config diff: {e}"
                ))
            })?;

        // Step 1b: Persist the project root for future reloads without an
        // extra filesystem scan. The fresh scan in the next step validates
        // the new configuration; a separate validation scan would be redundant.
        {
            let mut root = self.project_root.lock().await;
            *root = Some(project_root.to_path_buf());
        }

        let mut new_parser = BuildConfigParser::new();
        new_parser
            .scan_project_async(project_root.to_path_buf(), self.manifest_scan_depth)
            .await
            .map_err(|e| {
                self.record_config_scan_failure();
                HotUpdateError::relation(format!(
                    "Failed to scan project for new config state; rejecting candidate, full rebuild required: {e}"
                ))
            })?;

        // Step 2: Identify affected files with fine-grained narrowing.
        // Failures in fine-grained narrowing fall back to the extension-based
        // set (expected behavior); the new-config scan above guarantees we
        // have valid data for diffing and synthetic-node construction.
        let affected_files = match self
            .identify_affected_files_by_config_fine_grained(config_path, &old_parser, &new_parser)
            .await
        {
            Ok(files) => files,
            Err(error) => {
                tracing::warn!(
                    error = %error,
                    "Fine-grained config affected set failed; falling back to extension-based set"
                );
                self.identify_affected_files_by_config(config_path).await?
            }
        };

        if affected_files.is_empty() {
            tracing::info!(
                "No source files identified as affected by config change: {}; updating synthetic config node only",
                config_path.display()
            );
            // Continue to publish the synthetic config file alone so its
            // `config -> dependency` edges and file hash stay current even
            // when no source file imports a changed package.
        }

        // Step 3: Parse all affected files before replacing any old relation
        // data. This keeps the previous graph queryable if parsing fails.
        let file_processor = crate::hot_update::file_processor::FileProcessor::new()
            .with_license_config(self.license_header.clone());
        let mut rebuild_batch = BatchChangeResult::new();
        for file_path in &affected_files {
            // Storage identity stays project-relative even though the file is
            // read through its absolute on-disk path.
            let parse_path = cce_types::path::relativize(project_root, file_path);
            rebuild_batch
                .add_parse_result(file_processor.reparse_file(file_path, &parse_path).await?);
        }

        // Step 3b: Include an updated synthetic node for the changed config
        // file itself so the `config_file -> dependency` edges and file hash
        // in the relation graph reflect the new content. Delegates to the
        // parser's single source of truth for synthetic construction.
        {
            let synthetic_rel = cce_types::path::relativize(project_root, config_path);
            let synthetic = new_parser.synthetic_parsed_file_for(project_root, &synthetic_rel);
            let result = crate::hot_update::change::ParseResultWithChanges::new(
                config_path.to_path_buf(),
                synthetic,
                crate::hot_update::FileChangeType::Modified,
                false,
            );
            rebuild_batch.add_parse_result(result);
        }

        // Step 4: Publish the affected graph through the same canonical epoch
        // protocol used by ordinary hot updates. Reuse the freshly scanned
        // parser to avoid a third filesystem traversal in the candidate builder.
        let parser_ref = Some(&new_parser);
        self.publish_candidate_epoch_with_parser(operation_id, &rebuild_batch, true, parser_ref)
            .await
    }
}
