//! NL document export and manifest finalize.

use super::*;
use std::collections::HashSet;

use super::super::{FullIndexContext, IndexOrchestrator};
use crate::error::OrchestratorError;
use crate::index_state::{ModuleType, ModuleUpdateState};

impl IndexOrchestrator {
    pub(crate) async fn export_nl_documents(
        &self,
        ctx: &mut FullIndexContext,
    ) -> Result<(), OrchestratorError> {
        let Some(ref exporter) = self.nl_exporter else {
            return Ok(());
        };
        let Some(ref spool) = ctx.export_spool else {
            return Ok(());
        };
        let mut export_success = 0usize;
        let mut export_failed = 0usize;
        let mut exported_paths: Vec<std::path::PathBuf> = Vec::new();
        for file_path in spool.file_paths() {
            let chunks = match spool.load_chunks(&file_path) {
                Ok(chunks) => chunks,
                Err(error) => {
                    export_failed += 1;
                    tracing::warn!(
                        path = %file_path,
                        error = %error,
                        "Failed to load export chunks; skipping file without aborting export"
                    );
                    self.state_tracker
                        .mark_failed(
                            &std::path::PathBuf::from(&file_path),
                            ModuleType::Export,
                            crate::index_state::TrackerFailure::transient(error.to_string()),
                        )
                        .await
                        .unwrap_or_else(|e| {
                            tracing::warn!(error = %e, "State tracking operation failed");
                        });
                    ctx.errors.push(format!(
                        "NL document export skipped corrupt spool entry {file_path}: {error}"
                    ));
                    continue;
                }
            };
            self.state_tracker
                .update_module_state(
                    &std::path::PathBuf::from(&file_path),
                    ModuleType::Export,
                    ModuleUpdateState::Updating,
                )
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(error = %e, "State tracking operation failed");
                });
            let summary = spool.load_summary(&file_path).map_err(|error| {
                OrchestratorError::index(
                    "export_spool",
                    format!("Failed to load spooled summary for {file_path}: {error}"),
                )
            })?;
            let summary = summary.map(cce_export::ExportSummaryView::from);
            match exporter.export_file(&chunks, summary.as_ref()).await {
                Ok(_) => {
                    export_success += 1;
                    exported_paths.push(std::path::PathBuf::from(&file_path));
                    self.state_tracker
                        .mark_success(&std::path::PathBuf::from(&file_path), ModuleType::Export)
                        .await
                        .unwrap_or_else(|e| {
                            tracing::warn!(error = %e, "State tracking operation failed");
                        });
                }
                Err(e) => {
                    export_failed += 1;
                    tracing::warn!(
                        path = %file_path,
                        error = %e,
                        "Failed to export NL document"
                    );
                    self.state_tracker
                        .mark_failed(
                            &std::path::PathBuf::from(&file_path),
                            ModuleType::Export,
                            crate::index_state::TrackerFailure::transient(e.to_string()),
                        )
                        .await
                        .unwrap_or_else(|e| {
                            tracing::warn!(error = %e, "State tracking operation failed");
                        });
                    ctx.errors.push(format!(
                        "NL document export failed for {}: {}",
                        file_path, e
                    ));
                }
            }
        }

        if export_success > 0 || export_failed > 0 {
            tracing::info!(
                exported = export_success,
                failed = export_failed,
                files = exported_paths.len(),
                "NL document export completed after relation finalize"
            );
        }

        // Remove documents left over from source files that no longer
        // exist in the index (deleted files or newly excluded paths).
        // The full-index path re-exports only currently-indexed files,
        // so without this pass stale `.md` documents accumulate.
        let kept_sources: HashSet<String> = spool
            .file_paths()
            .into_iter()
            .map(|path| {
                cce_export::relative_source_path(&path, exporter.project_root())
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        match remove_stale_documents(exporter, &kept_sources).await {
            Ok(removed) => {
                if removed > 0 {
                    tracing::info!(
                        removed = removed,
                        "Removed stale NL documents after full index"
                    );
                }
            }
            Err(error) => {
                tracing::warn!(
                    error = %error,
                    "Failed to remove stale NL documents after full index"
                );
                ctx.errors.push(format!(
                    "Failed to remove stale NL documents after full index: {error}"
                ));
                ctx.all_batches_completed = false;
            }
        }
        Ok(())
    }
    /// Activate the operation manifest (or mark it failed) once the full index
    /// either completed or aborted, then GC stale generations.
    pub(crate) async fn finalize_manifest(
        &self,
        ctx: &mut FullIndexContext,
    ) -> Result<(), OrchestratorError> {
        if ctx.all_batches_completed {
            let relation_epoch = match ctx.published_relation_epoch {
                Some(epoch) => epoch,
                // No relation generation was produced by this operation; reuse
                // the currently active one (0 when none was ever published).
                None => self.storage.active_relation_epoch().await?,
            };
            if let Err(error) = self
                .storage
                .activate_project_manifest(&ctx.operation_id, relation_epoch)
                .await
            {
                if let Err(manifest_error) = self
                    .storage
                    .fail_project_manifest(
                        &ctx.operation_id,
                        &format!("manifest activation failed: {error}"),
                    )
                    .await
                {
                    tracing::error!(
                        operation_id = %ctx.operation_id,
                        error = %manifest_error,
                        "Failed to mark project manifest failed after activation error"
                    );
                }
                return Err(error);
            }
            let mut hash_error = None;
            let manifest_batches = match ctx.file_indexer.total_batches() {
                Ok(batches) => batches,
                Err(error) => {
                    hash_error = Some(error.to_string());
                    0
                }
            };
            for batch_index in 0..manifest_batches {
                let batch = match ctx.file_indexer.get_batch(batch_index) {
                    Ok(batch) => batch,
                    Err(error) => {
                        hash_error = Some(error);
                        break;
                    }
                };
                if let Err(error) = self.storage.publish_file_hashes(&batch).await {
                    hash_error = Some(error.to_string());
                    break;
                }
            }
            if let Some(error) = hash_error {
                if let Err(manifest_error) = self
                    .storage
                    .fail_project_manifest(
                        &ctx.operation_id,
                        &format!("file hash publication failed: {error}"),
                    )
                    .await
                {
                    tracing::error!(
                        operation_id = %ctx.operation_id,
                        error = %manifest_error,
                        "Failed to mark project manifest failed after file hash publication error"
                    );
                }
                return Err(OrchestratorError::index("file_hashes", error));
            }
            if let Err(error) = self.storage.gc_stale_generations().await {
                tracing::warn!(
                    operation_id = %ctx.operation_id,
                    error = %error,
                    "Generation GC after full-index publication failed"
                );
                ctx.errors.push(format!(
                    "Generation GC after full-index publication failed: {error}"
                ));
                ctx.all_batches_completed = false;
            }
        } else {
            let mut reason = "one or more required index stages did not complete".to_string();
            if ctx.errors.overflow() > 0 {
                reason.push_str(&format!(
                    "; {} further error details omitted past the detail cap",
                    ctx.errors.overflow()
                ));
            }
            if let Err(error) = self
                .storage
                .fail_project_manifest(&ctx.operation_id, &reason)
                .await
            {
                tracing::warn!(operation_id = %ctx.operation_id, error = %error, "Failed to mark index manifest candidate as failed");
            }
        }
        Ok(())
    }
}
