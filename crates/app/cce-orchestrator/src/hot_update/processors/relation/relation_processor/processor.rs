//! UpdateProcessor impl.

use async_trait::async_trait;
use std::path::Path;

use crate::hot_update::error::{HotUpdateError, Result};
use crate::hot_update::processors::trait_def::UpdateProcessor;

use crate::hot_update::processors::relation::relation_processor::RelationUpdateProcessor;

#[async_trait]
impl UpdateProcessor for RelationUpdateProcessor {
    fn name(&self) -> &'static str {
        "relation"
    }

    fn is_enabled(&self) -> bool {
        self.enabled
    }

    fn supports_config_reload(&self) -> bool {
        true
    }

    async fn prepare_operation(&self, ctx: &crate::operation::OperationContext) -> Result<()> {
        let Some(storage) = &self.storage else {
            return Ok(());
        };
        storage
            .begin_hot_update_candidate(&ctx.operation_id, ctx.resume)
            .await
            .map(|_| ())
            .map_err(|error| HotUpdateError::relation(error.to_string()))
    }

    async fn commit_operation(&self, ctx: &crate::operation::OperationContext) -> Result<()> {
        let Some(storage) = &self.storage else {
            return Ok(());
        };
        storage
            .activate_hot_update_candidate(&ctx.operation_id)
            .await
            .map_err(|error| HotUpdateError::relation(error.to_string()))?;
        if let Err(error) = storage.gc_stale_generations().await {
            tracing::warn!(error = %error, "Generation GC after relation publication failed");
        }
        // Compact the durable delta chain now that this operation's candidate
        // is active (and no operation is in flight). The publisher's
        // `maybe_compact` is a no-op below the thresholds and defers itself
        // when another publication candidate is detected.
        if let Some(publisher) = &self.publisher {
            let project_id = self.persistence_project_id()?;
            if let Err(error) = publisher.maybe_compact(project_id).await {
                tracing::warn!(
                    error = %error,
                    "Relation delta-chain compaction after commit failed; chain compaction deferred"
                );
            }
        }
        Ok(())
    }

    async fn abort_operation(
        &self,
        ctx: &crate::operation::OperationContext,
        reason: &str,
    ) -> Result<()> {
        let Some(storage) = &self.storage else {
            return Ok(());
        };
        storage
            .fail_hot_update_candidate(&ctx.operation_id, reason)
            .await
            .map_err(|error| HotUpdateError::relation(error.to_string()))
    }

    async fn reload_config(&self, config_path: &Path, project_root: &Path) -> Result<()> {
        // Only reload if this is a relevant config file
        if !Self::is_relevant_config(config_path) {
            tracing::debug!(
                "Config file {} is not relevant for relation processor, skipping reload",
                config_path.display()
            );
            return Ok(());
        }

        tracing::info!(
            "Reloading build configuration for: {}",
            config_path.display()
        );

        // Reload build configurations from project root
        self.reload_build_config(project_root).await?;

        tracing::info!(
            "Successfully reloaded build configuration for: {}",
            config_path.display()
        );

        Ok(())
    }

    async fn reload_all_configs(&self, project_root: &Path) -> Result<()> {
        tracing::info!(
            "Reloading all build configurations from: {}",
            project_root.display()
        );

        // Reload all build configurations from project root
        self.reload_build_config(project_root).await?;

        tracing::info!(
            "Successfully reloaded all build configurations from: {}",
            project_root.display()
        );

        Ok(())
    }

    async fn on_config_change(&self, config_path: &Path, project_root: &Path) -> Result<()> {
        // Standalone delivery for direct callers (e.g. full config reloads):
        // this path owns its own candidate lifecycle because no operation
        // pipeline is involved. Pipeline-driven config changes run through
        // `process_operation`'s ConfigChange branch instead, where
        // prepare/commit/abort drive the candidate.
        let operation_id = format!("config-hot-{}", uuid::Uuid::new_v4());
        if let Some(storage) = &self.storage {
            storage
                .begin_hot_update_candidate(&operation_id, false)
                .await
                .map_err(|error| HotUpdateError::relation(error.to_string()))?;
            match self
                .rebuild_affected_for_config(config_path, project_root, &operation_id)
                .await
            {
                Ok(_) => storage
                    .activate_hot_update_candidate(&operation_id)
                    .await
                    .map_err(|error| HotUpdateError::relation(error.to_string()))?,
                Err(error) => {
                    if let Err(fail_error) = storage
                        .fail_hot_update_candidate(&operation_id, &error.to_string())
                        .await
                    {
                        tracing::error!(
                            operation_id = %operation_id,
                            error = %fail_error,
                            "Failed to mark hot update candidate failed after config change error"
                        );
                    }
                    return Err(error);
                }
            }
        } else {
            self.rebuild_affected_for_config(config_path, project_root, &operation_id)
                .await?;
        }
        if let Some(publisher) = &self.publisher {
            let project_id = self.persistence_project_id()?;
            if let Err(error) = publisher.maybe_compact(project_id).await {
                tracing::warn!(
                    error = %error,
                    "Relation delta-chain compaction after config change failed; deferred"
                );
            }
        }

        tracing::info!(
            "Configuration change handled for: {}. Affected relation files were rebuilt.",
            config_path.display()
        );

        Ok(())
    }

    async fn process_operation(
        &self,
        ctx: &crate::operation::OperationContext,
        batch_result: &mut crate::hot_update::BatchChangeResult,
    ) -> crate::hot_update::Result<crate::operation::OperationProcessResult> {
        use crate::operation::{OperationMetrics, OperationProcessResult};
        use std::time::Instant;

        if !self.enabled {
            return Ok(OperationProcessResult {
                operation_id: ctx.operation_id.clone(),
                processed_files: 0,
                success_files: Vec::new(),
                failed_modules: Vec::new(),
                metrics: OperationMetrics::default(),
            });
        }

        // Configuration-change operations rebuild the affected relation files
        // through the pipeline's candidate protocol (prepare/commit/abort are
        // driven by the runtime); the change set is empty by design.
        if ctx.operation_type == crate::operation::OperationType::ConfigChange {
            let start = Instant::now();
            let config_path = ctx.config_path.as_deref().ok_or_else(|| {
                HotUpdateError::relation("ConfigChange operation requires a config path")
            })?;
            let store = self.metadata_store.as_ref().ok_or_else(|| {
                HotUpdateError::relation("config change requires normalized epoch persistence")
            })?;
            let project_root = self.project_root(store).await?;
            let processed_count = self
                .rebuild_affected_for_config(config_path, &project_root, &ctx.operation_id)
                .await?;
            return Ok(OperationProcessResult {
                operation_id: ctx.operation_id.clone(),
                processed_files: processed_count,
                success_files: Vec::new(),
                failed_modules: Vec::new(),
                metrics: OperationMetrics {
                    duration_ms: start.elapsed().as_millis() as i64,
                    llm_tokens_used: None,
                    llm_cost_usd: None,
                    error_count: 0,
                },
            });
        }

        if self.safe_mode {
            return Err(HotUpdateError::relation(format!(
                "relation hot update {} requires the unified snapshot publisher; full rebuild required",
                ctx.operation_id
            )));
        }

        let start = Instant::now();
        let processed_count = self
            .publish_candidate_epoch(&ctx.operation_id, batch_result, false)
            .await?;

        // All parse_result file paths are considered successes for relations
        // (individual failures are tracked inside publish_candidate_epoch).
        let success_files: Vec<String> = batch_result
            .parse_results
            .iter()
            .map(|r| r.file_path.to_string_lossy().to_string())
            .collect();

        tracing::trace!(
            operation_id = %ctx.operation_id,
            processed = processed_count,
            "Canonical relation candidate activated"
        );

        Ok(OperationProcessResult {
            operation_id: ctx.operation_id.clone(),
            processed_files: processed_count,
            success_files,
            failed_modules: Vec::new(),
            metrics: OperationMetrics {
                duration_ms: start.elapsed().as_millis() as i64,
                llm_tokens_used: None,
                llm_cost_usd: None,
                error_count: 0,
            },
        })
    }
}
