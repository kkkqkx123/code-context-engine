use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use super::EngineError;
use super::project_cache::ProjectCache;
use crate::runtime::{
    RelationRuntime, RelationRuntimeState, ServerRelationSnapshotPublisher, SnapshotIntegrity,
};
use cce_orchestrator::RelationSnapshotPublisher;
use cce_orchestrator::hot_update::processors::RelationUpdateProcessor;
use cce_orchestrator::index::StorageCoordinator;
use cce_orchestrator::query::retry_queue::RetryQueue;
use cce_storage_common::MetadataStorage;
use cce_types::relation::RelationSnapshotStore;

impl super::CodeContextEngine {
    /// Get or create project-specific RelationRuntime
    ///
    /// This method implements lazy loading with caching:
    /// 1. Try to get from cache (fast path)
    /// 2. If cache miss, create new runtime (slow path)
    /// 3. Cache for future requests
    pub async fn get_relation_runtime(
        &self,
        project_id: i64,
    ) -> Result<Arc<RelationRuntime>, EngineError> {
        // Fast path: check cache
        if let Some(runtime) = self.relation_runtime_cache.get(project_id).await {
            tracing::debug!(project_id, "RelationRuntime cache hit");
            self.refresh_relation_runtime_if_needed(project_id, &runtime)
                .await;
            return Ok(runtime);
        }

        // Cache miss - create new runtime
        tracing::info!(project_id, "Creating project-specific RelationRuntime");

        let runtime = Arc::new(RelationRuntime::new(project_id));

        // Double-check: another task may have inserted while we were building
        if let Some(existing) = self.relation_runtime_cache.get(project_id).await {
            tracing::debug!(project_id, "RelationRuntime found after double-check");
            return Ok(existing);
        }
        self.relation_runtime_cache
            .insert(project_id, runtime.clone())
            .await;

        tracing::info!(project_id, "Created and cached RelationRuntime");
        self.refresh_relation_runtime_if_needed(project_id, &runtime)
            .await;
        Ok(runtime)
    }

    /// Build the single publisher that owns relation epoch and runtime changes.
    pub async fn get_relation_snapshot_publisher(
        &self,
        project_id: i64,
    ) -> Result<Arc<dyn RelationSnapshotPublisher>, EngineError> {
        let store = self
            .metadata_store
            .for_project(project_id)
            .map_err(|e| EngineError::Config(format!("Failed to open project database: {e}")))?;
        let runtime = self.get_relation_runtime(project_id).await?;
        Ok(Arc::new(ServerRelationSnapshotPublisher::new(
            store, runtime,
        )))
    }

    /// Project ids whose relation runtime is rebuilding a full generation.
    ///
    /// Only cached runtimes are inspected: an unseen project has no rebuild in
    /// flight by definition, and materialising a runtime per known project to
    /// answer a diagnostic would defeat the purpose.
    pub async fn relation_rebuilding_projects(&self) -> Vec<i64> {
        let mut runtimes: Vec<(i64, Arc<RelationRuntime>)> = Vec::new();
        self.relation_runtime_cache
            .for_each(|project_id, runtime| runtimes.push((project_id, Arc::clone(runtime))))
            .await;
        let mut rebuilding = Vec::new();
        for (project_id, runtime) in runtimes {
            if runtime.get_capability_info().await.relation_rebuilding {
                rebuilding.push(project_id);
            }
        }
        rebuilding.sort_unstable();
        rebuilding
    }

    /// Settle an announced relation rebuild that failed outside the build.
    ///
    /// The orchestrator funnels its own terminal paths through the same
    /// publisher entry point; the engine reports hard failures that escape the
    /// run so a single code path owns the runtime transition. Notifications
    /// arriving outside an in-flight rebuild are ignored by the runtime.
    pub async fn notify_relation_rebuild_failure(
        &self,
        project_id: i64,
        operation_id: &str,
        reason: &str,
    ) -> Result<(), EngineError> {
        let publisher = self.get_relation_snapshot_publisher(project_id).await?;
        publisher
            .report_full_rebuild_failure(project_id, operation_id, reason)
            .await
            .map_err(|error| {
                EngineError::Index(cce_orchestrator::OrchestratorError::index(
                    "relation_rebuild_failure",
                    error.to_string(),
                ))
            })
    }

    async fn refresh_relation_runtime_if_needed(
        &self,
        project_id: i64,
        runtime: &Arc<RelationRuntime>,
    ) {
        let store = match self.metadata_store.for_project(project_id) {
            Ok(store) => store,
            Err(error) => {
                tracing::warn!(
                    project_id,
                    error = %error,
                    "Failed to open project database for relation runtime refresh"
                );
                return;
            }
        };
        // Contract reads only; each call borrows a connection briefly, so
        // the query path never holds the store across awaits.
        let active_epoch = match store.manifest_active(project_id).await {
            Ok(Some(manifest)) => manifest.relation_epoch,
            Ok(None) => match store
                .project_meta_get_int_optional(project_id, "active_relation_epoch")
                .await
            {
                Ok(value) => value.unwrap_or(0),
                Err(error) => {
                    tracing::warn!(
                        project_id,
                        error = %error,
                        "Failed to read active_relation_epoch for relation runtime refresh"
                    );
                    return;
                }
            },
            Err(error) => {
                tracing::warn!(project_id, error = %error, "Failed to read active project manifest");
                return;
            }
        };
        let state = runtime.get_state().await;
        let runtime_epoch = runtime.get_relation_epoch().await;
        if active_epoch <= runtime_epoch {
            // Self-healing: a Degraded runtime retries loading the
            // active epoch even when the epoch has not advanced (a failed
            // publish leaves the active epoch unchanged, but the underlying
            // data may now be loadable — e.g. a transient SQLite error, or a
            // later full index that was activated while the runtime stayed
            // degraded). Retries are throttled with an exponential backoff so
            // a persistent failure does not hammer the query path.
            if !matches!(state, RelationRuntimeState::Degraded) {
                return;
            }
            let metadata = runtime.get_metadata().await;
            let backoff_secs = Self::degraded_retry_backoff(metadata.failure_count);
            if let Some(last_attempt) = metadata.last_attempt_at {
                let elapsed_secs = last_attempt
                    .elapsed()
                    .map(|duration| duration.as_secs())
                    .unwrap_or(0);
                if elapsed_secs < backoff_secs {
                    return;
                }
            }
        }

        let shard_config = self
            .project_registry
            .get_or_load(project_id)
            .await
            .map(|entry| entry.config.relation.shard.clone())
            .unwrap_or_default();
        runtime.set_updating().await;
        match cce_codegraph::index::RelationSnapshotIndex::from_store(
            Arc::new(store.clone()),
            project_id,
            active_epoch,
            shard_config,
        ) {
            Ok(snapshot_index) => {
                // The published view holds only a bounded shard directory and
                // LRU; no full graph is loaded on the cold path. The contract
                // graph of the same epoch is loaded next to it so a restarted
                // process serves contract queries without re-indexing.
                let contract_graph = self
                    .load_contract_graph(project_id, active_epoch)
                    .await
                    .unwrap_or_else(|error| {
                        tracing::warn!(
                            project_id,
                            active_epoch,
                            %error,
                            "Failed to load the persisted contract graph; \
                             contract queries stay unavailable until the next publish"
                        );
                        None
                    });
                let layered = Arc::new(
                    cce_codegraph::index::LayeredSnapshotIndex::new(Arc::new(snapshot_index))
                        .with_contract_opt(contract_graph),
                );
                let analysis = crate::runtime::relation_analysis::load_or_build_analysis(
                    &store,
                    project_id,
                    active_epoch,
                    &layered,
                )
                .await;
                if let Some(analysis) = analysis.as_ref() {
                    crate::runtime::relation_analysis::persist_analysis(
                        &store,
                        project_id,
                        active_epoch,
                        analysis,
                    )
                    .await;
                }
                let layered = Arc::new((*layered).clone().with_analysis(analysis));
                runtime
                    .publish_layered_snapshot(
                        layered,
                        active_epoch,
                        SnapshotIntegrity::Full,
                        Some(format!("relation-epoch-{active_epoch}")),
                    )
                    .await;
            }
            Err(error) => {
                runtime
                    .report_failure(format!(
                        "failed to load active relation epoch {active_epoch}: {error}"
                    ))
                    .await;
            }
        }
    }

    /// Load the persisted contract graph of one relation epoch.
    ///
    /// A missing payload means the generation predates contract persistence or
    /// semantic extraction was disabled; a payload that cannot be projected is
    /// reported to the caller so it never turns into an empty graph.
    async fn load_contract_graph(
        &self,
        project_id: i64,
        epoch: i64,
    ) -> Result<Option<Arc<cce_contract::ContractGraph>>, EngineError> {
        let store = self
            .metadata_store
            .for_project(project_id)
            .map_err(|error| {
                EngineError::Config(format!("cannot open project database: {error}"))
            })?;
        let Some(snapshot) = store
            .contract_graph(project_id, epoch)
            .await
            .map_err(|error| EngineError::Config(format!("cannot read contract graph: {error}")))?
        else {
            return Ok(None);
        };
        let graph = cce_contract::ContractGraph::from_snapshot(snapshot)
            .map_err(|error| EngineError::Config(error.to_string()))?;
        Ok(Some(Arc::new(graph)))
    }

    /// Exponential backoff (seconds) before a Degraded relation runtime
    /// retries loading the active epoch: 1s, 2s, 4s, ... capped at 60s.
    fn degraded_retry_backoff(failure_count: u32) -> u64 {
        let exponent = failure_count.min(6);
        (1u64 << exponent).min(60)
    }

    /// Initialize relation runtime for a project (cold start loading)
    ///
    /// This is called during startup recovery to load a snapshot from SQLite.
    /// The contract graph of the same epoch is loaded next to the symbol
    /// snapshot so a restarted process serves contract queries without
    /// re-indexing; a load failure only costs the contract projection.
    pub async fn init_relation_runtime(
        &self,
        project_id: i64,
        snapshot_index: Arc<cce_codegraph::index::RelationSnapshotIndex>,
        relation_epoch: i64,
        integrity: SnapshotIntegrity,
        manifest_id: Option<String>,
    ) -> Result<(), EngineError> {
        let contract_graph = match self.load_contract_graph(project_id, relation_epoch).await {
            Ok(graph) => graph,
            Err(error) => {
                tracing::warn!(
                    project_id,
                    relation_epoch,
                    %error,
                    "Failed to load the persisted contract graph during startup recovery; \
                     contract queries stay unavailable until the next publish"
                );
                None
            }
        };
        let layered = Arc::new(
            cce_codegraph::index::LayeredSnapshotIndex::new(snapshot_index)
                .with_contract_opt(contract_graph),
        );
        let analysis = match self.metadata_store.for_project(project_id) {
            Ok(store) => {
                let analysis = crate::runtime::relation_analysis::load_or_build_analysis(
                    &store,
                    project_id,
                    relation_epoch,
                    &layered,
                )
                .await;
                if let Some(analysis) = analysis.as_ref() {
                    crate::runtime::relation_analysis::persist_analysis(
                        &store,
                        project_id,
                        relation_epoch,
                        analysis,
                    )
                    .await;
                }
                analysis
            }
            Err(error) => {
                tracing::warn!(
                    project_id,
                    relation_epoch,
                    error = %error,
                    "Failed to open project database for the relation analysis snapshot"
                );
                None
            }
        };
        let layered = Arc::new((*layered).clone().with_analysis(analysis));
        let runtime = self.get_relation_runtime(project_id).await?;
        runtime
            .publish_layered_snapshot(layered, relation_epoch, integrity, manifest_id)
            .await;
        Ok(())
    }

    /// Republish the current durable relation state through the unified path.
    ///
    /// The round-local full-index builder no longer exists after publish, so
    /// this path never reads a builder graph (which would be empty). It
    /// reloads the active epoch from storage (base plus deltas merged) or
    /// from the process-local runtime and republishes it as a new full epoch
    /// with shared ownership. Deletions themselves flow through the
    /// hot-update delta path; this helper only compacts the durable state
    /// when a full republish is explicitly required.
    pub async fn publish_relation_snapshot_from_orchestrator(
        &self,
        project_id: i64,
    ) -> Result<(), EngineError> {
        let store = self
            .metadata_store
            .for_project(project_id)
            .map_err(|e| EngineError::Config(format!("Failed to open project database: {e}")))?;
        let active_epoch =
            {
                match store.manifest_active(project_id).await.map_err(|e| {
                    EngineError::Config(format!("Failed to read active manifest: {e}"))
                })? {
                    Some(manifest) => manifest.relation_epoch,
                    None => store
                        .project_meta_get_int_optional(project_id, "active_relation_epoch")
                        .await
                        .map_err(|e| EngineError::Config(e.to_string()))?
                        .unwrap_or(0),
                }
            };
        if active_epoch <= 0 {
            let message =
                "cannot republish relation state without an active epoch; full rebuild required";
            self.report_relation_failure(project_id, message.to_string())
                .await?;
            return Err(EngineError::Config(message.to_string()));
        }
        let shard_config = self
            .project_registry
            .get_or_load(project_id)
            .await
            .map(|entry| entry.config.relation.shard)
            .unwrap_or_default();
        let base_epoch = store
            .find_base_epoch(project_id, active_epoch)
            .map_err(|e| EngineError::Config(format!("cannot find base epoch: {e}")))?
            .unwrap_or(active_epoch);
        let base = cce_codegraph::index::RelationSnapshotIndex::from_store(
            Arc::new(store.clone()),
            project_id,
            base_epoch,
            shard_config.clone(),
        )
        .map_err(|e| EngineError::Config(format!("Failed to open base epoch: {e}")))?;
        let deltas = store
            .get_delta_chain(project_id, base_epoch, active_epoch)
            .map_err(|e| EngineError::Config(format!("cannot read delta chain: {e}")))?;
        let layered = cce_codegraph::index::LayeredSnapshotIndex::with_deltas(
            Arc::new(base),
            deltas.into_iter().map(Arc::new).collect(),
        )
        .map_err(|error| EngineError::Config(error.to_string()))?;
        let config_fingerprint = store
            .snapshot_manifest(project_id, active_epoch)
            .await
            .map_err(|e| EngineError::Config(format!("cannot read manifest: {e}")))?
            .map(|manifest| manifest.config_fingerprint)
            .unwrap_or_else(|| "maintenance-republish".to_string());
        let artifact = match layered.build_artifact(
            config_fingerprint,
            cce_types::SnapshotArtifactOptions::default()
                .with_shard_items(shard_config.max_shard_items),
        ) {
            Ok(artifact) => artifact,
            Err(error) => {
                self.report_relation_failure(project_id, error.to_string())
                    .await?;
                return Err(EngineError::Config(error.to_string()));
            }
        };
        let publisher = self.get_relation_snapshot_publisher(project_id).await?;
        // Maintenance republishing keeps the generation's contract graph and
        // carries its facts forward; nothing is re-resolved here.
        let contract = match self.load_contract_graph(project_id, active_epoch).await {
            Ok(Some(graph)) => Some(cce_orchestrator::index::ContractGeneration {
                graph,
                facts: cce_orchestrator::index::ContractFactWrite::CarryForward,
            }),
            Ok(None) => None,
            Err(error) => {
                tracing::warn!(
                    project_id,
                    active_epoch,
                    %error,
                    "Failed to load the contract graph before a maintenance republish"
                );
                None
            }
        };
        if let Err(error) = publisher
            .publish(
                project_id,
                &format!(
                    "maintenance-{}",
                    chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
                ),
                &artifact,
                contract,
            )
            .await
        {
            self.report_relation_failure(project_id, error.to_string())
                .await?;
            return Err(EngineError::Index(error.into()));
        }
        Ok(())
    }

    /// Publish an HTTP incremental relation operation through the same complete
    /// candidate builder used by file-watch updates.
    pub async fn publish_relation_incremental_candidate(
        &self,
        project_id: i64,
        operation_id: &str,
        batch_result: &cce_orchestrator::hot_update::BatchChangeResult,
    ) -> Result<usize, EngineError> {
        let project = self
            .project_registry
            .get_or_load(project_id)
            .await
            .map_err(|error| EngineError::Config(error.to_string()))?;
        let store = self
            .metadata_store
            .for_project(project_id)
            .map_err(|error| {
                EngineError::Config(format!("Failed to open project database: {error}"))
            })?;
        let publisher = self.get_relation_snapshot_publisher(project_id).await?;
        let group_id =
            cce_storage_common::generate_project_group_id(project_id, &project.metadata.root_path);
        let storage = Arc::new(
            StorageCoordinator::new(project_id)
                .map_err(|error| EngineError::Config(error.to_string()))?
                .with_metadata_store(store.clone())
                .with_vector(self.vector.clone())
                .with_fulltext_store(self.fulltext.clone())
                .with_embedder(self.embedder.clone())
                .with_project_group_id(group_id),
        );
        storage
            .begin_hot_update_candidate(operation_id, false)
            .await
            .map_err(|error| EngineError::Config(error.to_string()))?;
        let mut processor = RelationUpdateProcessor::with_persistence_and_config(
            store,
            Path::new(&project.metadata.root_path),
            project_id,
        )
        .with_publisher(publisher.clone());
        if let Some(registry) = self.load_plugin_registry(project_id, &project).await {
            processor = processor.with_plugin_registry(registry);
        }
        processor.set_relation_config(&project.config.relation);
        processor.set_license_config(&project.config.license_header);
        let result = match processor
            .with_storage(storage.clone())
            .publish_batch(operation_id, batch_result)
            .await
        {
            Ok(result) => result,
            Err(error) => {
                let _ = storage
                    .fail_hot_update_candidate(operation_id, &error.to_string())
                    .await;
                return Err(EngineError::Config(error.to_string()));
            }
        };
        storage
            .activate_hot_update_candidate(operation_id)
            .await
            .map_err(|error| EngineError::Config(error.to_string()))?;
        if let Err(error) = publisher.maybe_compact(project_id).await {
            tracing::warn!(
                error = %error,
                "Relation delta-chain compaction after HTTP incremental publish failed; deferred"
            );
        }
        Ok(result)
    }

    /// Publish a verified empty relation graph for project-wide clear actions.
    pub async fn publish_empty_relation_snapshot(
        &self,
        project_id: i64,
    ) -> Result<(), EngineError> {
        let publisher = self.get_relation_snapshot_publisher(project_id).await?;
        let snapshot = cce_types::CanonicalRelationSnapshot::new("maintenance-empty".to_string());
        let artifact =
            cce_types::CanonicalSnapshotArtifact::from_snapshot(&snapshot, Default::default())
                .map_err(|error| EngineError::Config(error.to_string()))?;
        publisher
            .publish(
                project_id,
                &format!(
                    "maintenance-empty-{}",
                    chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
                ),
                &artifact,
                None,
            )
            .await
            .map_err(cce_orchestrator::OrchestratorError::from)?;
        Ok(())
    }

    /// Report a relation runtime failure
    pub async fn report_relation_failure(
        &self,
        project_id: i64,
        error: String,
    ) -> Result<(), EngineError> {
        let runtime = self.get_relation_runtime(project_id).await?;
        runtime.report_failure(error).await;
        Ok(())
    }

    /// Get relation runtime capability info for API responses
    pub async fn get_relation_capability_info(
        &self,
        project_id: i64,
    ) -> Result<crate::runtime::RelationCapabilityInfo, EngineError> {
        let runtime = self.get_relation_runtime(project_id).await?;
        let mut info = runtime.get_capability_info().await;
        let active_epoch = match self.metadata_store.for_project(project_id) {
            Ok(store) => {
                match store
                    .project_meta_get_int_optional(project_id, "active_relation_epoch")
                    .await
                {
                    Ok(value) => value.unwrap_or(0),
                    Err(error) => {
                        tracing::warn!(
                            project_id,
                            error = %error,
                            "Failed to read active_relation_epoch for capability info"
                        );
                        0
                    }
                }
            }
            Err(_) => 0,
        };
        info.active_epoch = active_epoch;
        info.runtime_epoch = info.relation_epoch;
        info.rebuild_required = info.rebuild_required || active_epoch != info.runtime_epoch;
        Ok(info)
    }

    /// Remove relation runtime for a project (cleanup on deletion)
    pub async fn remove_relation_runtime(&self, project_id: i64) {
        if let Some(runtime) = self.relation_runtime_cache.remove(project_id).await {
            runtime.clear().await;
            tracing::info!(project_id, "Removed RelationRuntime from cache");
        }
    }

    /// Get all relation runtimes (for debugging/monitoring)
    pub async fn get_all_relation_runtimes(&self) -> HashMap<i64, Arc<RelationRuntime>> {
        let mut result = HashMap::new();
        self.relation_runtime_cache
            .for_each(|pid, runtime| {
                result.insert(pid, runtime.clone());
            })
            .await;
        result
    }

    /// Get the per-project retry queue cache
    pub fn retry_queue(&self) -> &ProjectCache<RetryQueue> {
        &self.retry_queue
    }

    /// Get or create the retry queue for a specific project
    pub async fn get_retry_queue(&self, project_id: i64) -> Arc<RetryQueue> {
        self.retry_queue
            .get_or_insert_with(project_id, || Arc::new(RetryQueue::new()))
            .await
    }

    /// Number of queued queries for a specific project.
    pub async fn retry_queue_len_for_project(&self, project_id: i64) -> usize {
        self.get_retry_queue(project_id).await.len().await
    }

    /// Number of dead-lettered queries for a specific project.
    pub async fn retry_queue_dead_len_for_project(&self, project_id: i64) -> usize {
        self.get_retry_queue(project_id).await.dead_len().await
    }

    /// Snapshot of dead-lettered queries for a specific project.
    pub async fn retry_queue_dead_snapshot_for_project(
        &self,
        project_id: i64,
    ) -> Vec<(String, u32)> {
        self.get_retry_queue(project_id).await.dead_snapshot().await
    }

    /// Clear the retry queue for a specific project.
    pub async fn clear_retry_queue_for_project(&self, project_id: i64) {
        self.get_retry_queue(project_id).await.clear().await;
    }

    /// Clear the dead-letter list for a specific project.
    pub async fn clear_retry_queue_dead_for_project(&self, project_id: i64) -> usize {
        let queue = self.get_retry_queue(project_id).await;
        let cleared = queue.dead_len().await;
        queue.clear_dead().await;
        cleared
    }

    /// Process the retry queue for a specific project.
    ///
    /// Delegates to the query coordinator so retries run the same
    /// view-sharing, caching, and re-queue policy as live queries.
    /// Returns the number of queries processed.
    pub async fn process_retry_queue(&self, project_id: i64) -> Result<usize, EngineError> {
        let coordinator = self.build_query_coordinator(project_id).await?;
        Ok(coordinator.process_retry_queue().await)
    }

    /// Get the total number of queued queries across all projects
    pub async fn retry_queue_total_len(&self) -> usize {
        let queues: Vec<Arc<RetryQueue>> = {
            let mut result = Vec::new();
            self.retry_queue
                .for_each(|_, rq| {
                    result.push(rq.clone());
                })
                .await;
            result
        };
        let mut total = 0;
        for q in queues {
            total += q.len().await;
        }
        total
    }

    /// Get the total number of dead-lettered queries across all projects
    pub async fn retry_queue_total_dead_len(&self) -> usize {
        let queues: Vec<Arc<RetryQueue>> = {
            let mut result = Vec::new();
            self.retry_queue
                .for_each(|_, rq| {
                    result.push(rq.clone());
                })
                .await;
            result
        };
        let mut total = 0;
        for q in queues {
            total += q.dead_len().await;
        }
        total
    }

    /// Snapshot of dead-lettered queries across all projects:
    /// (query text, retry count), oldest first.
    pub async fn retry_queue_dead_snapshot(&self) -> Vec<(String, u32)> {
        let queues: Vec<Arc<RetryQueue>> = {
            let mut result = Vec::new();
            self.retry_queue
                .for_each(|_, rq| {
                    result.push(rq.clone());
                })
                .await;
            result
        };
        let mut entries = Vec::new();
        for q in queues {
            entries.extend(q.dead_snapshot().await);
        }
        entries
    }

    /// Discard the dead-letter lists of all retry queues
    pub async fn clear_all_retry_queue_dead(&self) -> usize {
        let queues: Vec<Arc<RetryQueue>> = {
            let mut result = Vec::new();
            self.retry_queue
                .for_each(|_, rq| {
                    result.push(rq.clone());
                })
                .await;
            result
        };
        let mut cleared = 0;
        for q in queues {
            cleared += q.dead_len().await;
            q.clear_dead().await;
        }
        cleared
    }

    /// Clear all retry queues across all projects
    pub async fn clear_all_retry_queues(&self) {
        let queues: Vec<Arc<RetryQueue>> = {
            let mut result = Vec::new();
            self.retry_queue
                .for_each(|_, rq| {
                    result.push(rq.clone());
                })
                .await;
            result
        };
        for q in queues {
            q.clear().await;
        }
    }
}
