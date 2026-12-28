use std::path::Path;

use super::EngineError;
use crate::runtime::{ProjectMeta, RecoveryResult, SnapshotIntegrity, StartupRecoveryCoordinator};
use cce_codegraph::index::snapshot_loader::RelationSnapshotLoader;
use cce_orchestrator::query::types::{QueryOptions, QueryResult};
use cce_orchestrator::{IndexOptions, IndexResult};
use cce_storage_common::MetadataStorage;
use cce_types::relation::RelationSnapshotStore;

impl super::CodeContextEngine {
    // --- Index operations ---

    /// Recover all unfinished operations for a specific project
    ///
    /// This should be called once per project after engine initialization to ensure
    /// any operations that were interrupted are resumed properly.
    /// Returns the count of operations recovered.
    pub async fn recover_unfinished_operations_for_project(
        &self,
        project_id: i64,
    ) -> Result<u32, EngineError> {
        tracing::info!(project_id, "Starting recovery of unfinished operations");

        let operation_coordinator = self.get_operation_coordinator(project_id).await?;
        let recovered_count = operation_coordinator
            .recover_unfinished_operations()
            .await
            .map_err(|e| {
                EngineError::Index(cce_orchestrator::OrchestratorError::index(
                    "recovery",
                    format!("Failed to recover operations: {}", e),
                ))
            })?;

        if recovered_count > 0 {
            tracing::info!(
                project_id,
                recovered_count = recovered_count,
                "Successfully recovered unfinished operations"
            );
        } else {
            tracing::debug!(project_id, "No unfinished operations to recover");
        }

        Ok(recovered_count)
    }

    /// Run a manual dead-letter truncate-retry pass for a project.
    ///
    /// The manual path ignores the per-project enable switch (the periodic
    /// sweep honours it) but still respects the one-truncate-attempt rule
    /// enforced by the state tracker.
    pub async fn retry_dead_letters(
        &self,
        project_id: i64,
    ) -> Result<cce_orchestrator::DeadLetterRetryReport, EngineError> {
        let orchestrator = self.get_orchestrator(project_id).await?;
        let mut orchestrator = orchestrator.lock().await;
        orchestrator
            .retry_dead_letter_with_truncation()
            .await
            .map_err(EngineError::Index)
    }

    /// List the dead-letter files of a project for observability and manual ops.
    ///
    /// Returns the raw tracker states; the API layer projects them into
    /// response models. Acknowledged dead letters stay visible here until the
    /// tracker filters them (see `get_dead_letters`).
    pub async fn dead_letters(
        &self,
        project_id: i64,
    ) -> Result<Vec<cce_orchestrator::FileUpdateState>, EngineError> {
        let orchestrator = self.get_orchestrator(project_id).await?;
        let orchestrator = orchestrator.lock().await;
        Ok(orchestrator.state_tracker().get_dead_letters().await)
    }

    /// Run a dead-letter truncate-retry pass restricted to specific files.
    ///
    /// Empty `files` means all candidates. The manual path ignores the
    /// per-project enable switch (the periodic sweep honours it) but still
    /// respects the one-truncate-attempt rule enforced by the state tracker.
    pub async fn retry_dead_letters_for_files(
        &self,
        project_id: i64,
        files: &[String],
    ) -> Result<cce_orchestrator::DeadLetterRetryReport, EngineError> {
        let orchestrator = self.get_orchestrator(project_id).await?;
        let mut orchestrator = orchestrator.lock().await;
        let filter = (!files.is_empty()).then_some(files);
        orchestrator
            .retry_dead_letters_for_files(filter)
            .await
            .map_err(EngineError::Index)
    }

    /// Acknowledge the dead letter(s) of one file so they stop participating
    /// in retry passes. `module = None` acknowledges every dead-lettered
    /// module of the file. Returns the number of module records updated.
    pub async fn acknowledge_dead_letter(
        &self,
        project_id: i64,
        file_path: &str,
        module: Option<cce_orchestrator::ModuleType>,
    ) -> Result<usize, EngineError> {
        let orchestrator = self.get_orchestrator(project_id).await?;
        let orchestrator = orchestrator.lock().await;
        orchestrator
            .state_tracker()
            .acknowledge_dead_letter(Path::new(file_path), module)
            .await
            .map_err(|e| {
                EngineError::Index(cce_orchestrator::OrchestratorError::index(
                    "dead_letter_acknowledge",
                    e.to_string(),
                ))
            })
    }

    /// Perform startup recovery for a project
    ///
    /// This triggers the complete recovery sequence:
    /// 1. File classification based on content hash and timestamps
    /// 2. Re-parse queue processing for modified files
    /// 3. Resync queue processing for incomplete files
    /// 4. RelationIndex metadata collection
    ///
    /// Returns recovery statistics for monitoring and logging.
    ///
    /// **Integration**: See [`crate::runtime::StartupCoordinator`] for the
    /// recommended integration pattern in application startup.
    pub async fn recover_project_startup_state(
        &self,
        project_id: i64,
    ) -> Result<RecoveryResult, EngineError> {
        tracing::info!(project_id, "Starting project startup recovery");

        let metadata_store = self
            .metadata_store
            .for_project(project_id)
            .map_err(|e| EngineError::Config(format!("Failed to open project database: {e}")))?;

        let coordinator = StartupRecoveryCoordinator::new(metadata_store.clone());

        // A failed orchestrator lookup leaves startup recovery running without
        // relation rehydration; make that degradation visible.
        let orchestrator = match self.get_orchestrator(project_id).await {
            Ok(orchestrator) => Some(orchestrator),
            Err(error) => {
                tracing::error!(
                    project_id,
                    %error,
                    "Failed to acquire orchestrator during startup recovery"
                );
                None
            }
        };

        let mut result: RecoveryResult = coordinator
            .recover_project(project_id, orchestrator)
            .await
            .map_err(|e| EngineError::Recovery(format!("Startup recovery failed: {}", e)))?;

        // After file recovery, load the relation generation selected by the
        // project manifest. Legacy projects without a manifest retain the
        // previous project-meta fallback.
        let meta = ProjectMeta::load(&metadata_store, project_id)
            .await
            .map_err(|e| {
                EngineError::Recovery(format!("Failed to read project meta after recovery: {}", e))
            })?;
        let relation_epoch = metadata_store
            .manifest_active(project_id)
            .await
            .map_err(|error| EngineError::Recovery(error.to_string()))?
            .map(|manifest| manifest.relation_epoch)
            .unwrap_or(meta.active_relation_epoch);

        if relation_epoch > 0 {
            // A delta tail is verified against its base epoch, then served
            // through the registry view that replays the persisted chain.
            let base_epoch = metadata_store
                .find_base_epoch(project_id, relation_epoch)
                .unwrap_or(Some(relation_epoch))
                .unwrap_or(relation_epoch);
            let verified =
                RelationSnapshotLoader::validate_epoch(&metadata_store, project_id, base_epoch);
            let facade = verified.and_then(|_| {
                self.snapshot_registry.get_or_load(
                    &metadata_store,
                    project_id,
                    relation_epoch,
                    &self.shard_config,
                )
            });
            match facade {
                Ok(layered) => {
                    result.entity_count = layered.function_count();
                    result.relation_count = layered.resolved_relation_count();
                    // Manifest, counts and canonical fingerprint were verified
                    // without materializing the full graph.
                    let integrity = if result.entity_count == 0 {
                        SnapshotIntegrity::Empty
                    } else {
                        SnapshotIntegrity::Full
                    };
                    let manifest_id = metadata_store
                        .snapshot_manifest(project_id, relation_epoch)
                        .await
                        .map_err(|error| EngineError::Recovery(error.to_string()))?
                        .map(|manifest| manifest.operation_id);

                    self.init_relation_runtime(
                        project_id,
                        layered,
                        relation_epoch,
                        integrity,
                        manifest_id,
                    )
                    .await?;
                    tracing::info!(
                        project_id,
                        epoch = relation_epoch,
                        entity_count = result.entity_count,
                        relation_count = result.relation_count,
                        ?integrity,
                        "Loaded relation snapshot from SQLite during startup recovery"
                    );
                }
                Err(e) => {
                    tracing::warn!(
                        project_id,
                        epoch = relation_epoch,
                        error = %e,
                        "Failed to load relation snapshot from SQLite, runtime will remain Unloaded"
                    );
                }
            }
        }

        Ok(result)
    }

    /// Execute full indexing with project-specific configuration
    pub async fn index(
        &self,
        project_id: i64,
        mut options: IndexOptions,
    ) -> Result<IndexResult, EngineError> {
        // Generate unique operation ID using timestamp
        let operation_id = format!("full_index_{}", chrono::Utc::now().timestamp_millis());

        // Get project configuration (with cache)
        let project_entry = self
            .project_registry
            .get_or_load(project_id)
            .await
            .map_err(|e| EngineError::Config(format!("Failed to load project config: {}", e)))?;
        options.root_dir = Path::new(&project_entry.metadata.root_path).to_path_buf();

        // Request full-index operation in coordinator
        let operation_coordinator = self.get_operation_coordinator(project_id).await?;
        operation_coordinator
            .request_full_index(
                operation_id.clone(),
                options.root_dir.to_string_lossy().to_string(),
            )
            .await
            .map_err(|e| {
                EngineError::Index(cce_orchestrator::OrchestratorError::index(
                    "full_index",
                    format!("Failed to request operation: {}", e),
                ))
            })?;

        // Dequeue to acquire exclusive execution right (marks operation as active).
        // Without this gate, multiple index() calls could run concurrently.
        // The active state is persisted to the database for crash recovery.
        operation_coordinator
            .execute_next_operation()
            .await
            .map_err(|e| {
                EngineError::Index(cce_orchestrator::OrchestratorError::index(
                    "full_index",
                    format!("Failed to dequeue operation: {}", e),
                ))
            })?
            .ok_or_else(|| {
                EngineError::Index(cce_orchestrator::OrchestratorError::index(
                    "full_index",
                    "Another operation is already active, cannot execute concurrently".to_string(),
                ))
            })?;

        // Apply project-specific scanner configuration to index options
        tracing::debug!(
            project_id,
            project_name = project_entry.metadata.name,
            operation_id = %operation_id,
            "Applying project-specific configuration for indexing"
        );

        // Override with project-specific settings if configured
        let project_config = &project_entry.config;

        // Apply project indexer config
        let indexer_config = &project_config.orchestrator.indexer;
        // The merged effective configuration decides the file universe.
        // Non-empty caller values are explicit request overrides and win;
        // empty values fall back to the effective configuration.
        if options.extensions.is_empty() {
            options.extensions = indexer_config.extensions.clone();
            tracing::debug!(
                project_id,
                extensions_count = options.extensions.len(),
                "Applied project-specific file extensions"
            );
        }
        if options.exclude_dirs.is_empty() {
            options.exclude_dirs = indexer_config.exclude_dirs.clone();
            tracing::debug!(
                project_id,
                exclude_dirs_count = options.exclude_dirs.len(),
                "Applied project-specific exclude directories"
            );
        }
        options.store_vectors = indexer_config.store_vectors;
        options.store_bm25 = indexer_config.store_bm25;
        options.store_summaries = indexer_config.store_summaries;
        options.build_relations =
            indexer_config.build_relations && project_config.relation.index.enabled;
        // Scanner behavior always follows the effective configuration.
        options.respect_gitignore = project_config.scanner.respect_gitignore;
        options.additional_ignore_patterns = project_config.scanner.gitignore_patterns.clone();
        options.parallelism = project_config.scanner.parallelism;

        // Get project-specific orchestrator (with project batch config)
        let orchestrator = self.get_orchestrator(project_id).await?;
        let mut orchestrator = orchestrator.lock().await;

        // Save build_relations flag before moving options
        let build_relations = options.build_relations;

        // Execute indexing operation. On hard failure the queue's active flag
        // must be cleared here, otherwise every subsequent operation for this
        // project is blocked by the dequeue gate.
        let result: IndexResult = match orchestrator.execute(options).await {
            Ok(result) => result,
            Err(error) => {
                // A hard failure can escape before the orchestrator settles an
                // announced relation rebuild; report it here so the query
                // runtime never stays in the updating state. The runtime
                // ignores the notification when no rebuild is in flight.
                if build_relations
                    && let Err(notify_error) = self
                        .notify_relation_rebuild_failure(
                            project_id,
                            &operation_id,
                            &error.to_string(),
                        )
                        .await
                {
                    tracing::warn!(
                        project_id,
                        operation_id = %operation_id,
                        error = %notify_error,
                        "Failed to settle the relation runtime after a hard index failure"
                    );
                }
                if let Err(clear_error) = operation_coordinator
                    .clear_active_by_operation(&operation_id)
                    .await
                {
                    tracing::warn!(
                        project_id,
                        operation_id = %operation_id,
                        error = %clear_error,
                        "Failed to clear active flag after indexing error"
                    );
                }
                return Err(EngineError::Index(error));
            }
        };

        // `IndexOrchestrator` publishes complete relation snapshots through
        // the injected publisher before returning a successful result.
        let published = !build_relations || result.is_success();
        if build_relations && !result.is_success() {
            // Block publication on partial/incomplete result
            tracing::warn!(
                project_id,
                "Blocking relation snapshot publication due to incomplete indexing outcome"
            );
        }

        // Complete operation ONLY after successful publish
        if published {
            operation_coordinator
                .complete_operation()
                .await
                .map_err(|e| {
                    EngineError::Index(cce_orchestrator::OrchestratorError::index(
                        "full_index",
                        format!("Failed to complete operation: {}", e),
                    ))
                })?;

            // 4.B.2: Trigger catch-up hot update for accumulated watch events.
            // During full-index, watcher events accumulate in pending_watch_changes
            // but run_operation() is blocked by the dequeue gate. After completion,
            // we drain them immediately so the watcher is back in sync.
            if let Ok(hot_coordinator) = self.get_hot_update_coordinator(project_id).await {
                let mut hot = hot_coordinator.lock().await;
                if hot.has_pending_changes().await {
                    tracing::info!(
                        project_id,
                        "Triggering catch-up hot update after full index"
                    );
                    if let Err(e) = hot.force_update().await {
                        // Non-fatal: watcher will retry on next notification
                        tracing::warn!(
                            project_id,
                            error = %e,
                            "Catch-up hot update failed (non-fatal)"
                        );
                    }
                } else {
                    tracing::debug!(project_id, "No pending watch changes after full index");
                }
            }
        } else {
            let reason = if result.errors().is_empty() {
                "full_index publish failed or incomplete result".to_string()
            } else {
                result.errors().join("; ")
            };
            // The index checkpoint is intentionally left in progress: an
            // incomplete full index must stay resumable, and file-level
            // checkpoint records decide which batches are retried next run.
            if let Err(error) = operation_coordinator
                .clear_active_by_operation(&operation_id)
                .await
            {
                tracing::warn!(
                    operation_id = %operation_id,
                    error = %error,
                    "Failed to clear active flag after full-index failure"
                );
            }
            tracing::warn!(
                project_id,
                operation_id = %operation_id,
                reason = %reason,
                "Active flag cleared after incomplete full index; checkpoint remains resumable"
            );
        }

        Ok(result)
    }

    // --- Query operations ---

    /// Search for code with project-specific configuration.
    ///
    /// Delegates to the per-request query coordinator so capability checks,
    /// timeouts, retry handling, shared caching, and metrics match the
    /// shared query service path. No direct searcher call lives here.
    pub async fn search(
        &self,
        project_id: i64,
        options: &QueryOptions,
    ) -> Result<QueryResult, EngineError> {
        if options.project_id <= 0 {
            return Err(EngineError::Config(
                "QueryOptions.project_id must be positive".to_string(),
            ));
        }
        if options.project_id != project_id {
            return Err(EngineError::Config(format!(
                "QueryOptions.project_id ({}) does not match the engine project_id ({})",
                options.project_id, project_id
            )));
        }
        let coordinator = self.build_query_coordinator(project_id).await?;
        coordinator
            .search(options)
            .await
            .map_err(EngineError::Query)
    }

    /// Fuzzy file-path search scoped to one project.
    ///
    /// Delegates to the query coordinator so local and remote branches
    /// share one root-resolution and availability policy.
    pub async fn search_file_paths(
        &self,
        project_id: i64,
        query: &str,
        limit: usize,
        options: &cce_orchestrator::query::files::FileSearchOptions,
    ) -> Result<Vec<String>, EngineError> {
        let coordinator = self.build_query_coordinator(project_id).await?;
        coordinator
            .search_file_paths(query, limit, options)
            .await
            .map_err(EngineError::Query)
    }

    /// File search with size and line-count metadata.
    ///
    /// Delegates to the query coordinator; shares the matcher and ordering
    /// with [`Self::search_file_paths`].
    pub async fn search_files(
        &self,
        project_id: i64,
        query: &str,
        limit: usize,
        options: &cce_orchestrator::query::files::FileSearchOptions,
    ) -> Result<Vec<cce_orchestrator::query::FileHit>, EngineError> {
        let coordinator = self.build_query_coordinator(project_id).await?;
        coordinator
            .search_files(query, limit, options)
            .await
            .map_err(EngineError::Query)
    }
}
