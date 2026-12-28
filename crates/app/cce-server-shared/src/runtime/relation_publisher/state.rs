//! Publisher state and compaction config.

use std::sync::Arc;

use cce_orchestrator::index::MetadataStore;
use cce_orchestrator::index::ResolutionPipelineService;
use tokio::sync::Mutex;

use super::super::RelationRuntime;

pub struct CompactionConfig {
    /// Maximum number of deltas in a chain before compaction is triggered.
    pub max_chain_length: usize,
    /// Maximum cumulative delta size as a fraction of base snapshot size.
    /// Compaction is triggered when `cumulative_delta_size > max_delta_ratio * base_size`.
    pub max_delta_ratio: f64,
}

impl Default for CompactionConfig {
    fn default() -> Self {
        Self {
            max_chain_length: 10,
            max_delta_ratio: 0.2,
        }
    }
}

/// Publishes SQLite's canonical relation epoch and its process-local runtime
/// projection as one serialized operation.
pub struct ServerRelationSnapshotPublisher {
    pub(crate) store: MetadataStore,
    pub(crate) runtime: Arc<RelationRuntime>,
    pub(crate) writer: ResolutionPipelineService,
    pub(crate) publish_lock: Arc<Mutex<()>>,
    pub(crate) shard_config: cce_types::ShardQueryConfig,
    /// Single materialization owner shared with the hot-update builder,
    /// the query runtime loaders, and export enhancement.
    pub(crate) snapshot_registry: Arc<cce_codegraph::index::SnapshotRegistry>,
}

impl ServerRelationSnapshotPublisher {
    pub fn new(store: MetadataStore, runtime: Arc<RelationRuntime>) -> Self {
        Self {
            writer: ResolutionPipelineService::new(store.clone()),
            store,
            publish_lock: runtime.publication_lock(),
            runtime,
            shard_config: cce_types::ShardQueryConfig::default(),
            snapshot_registry: Arc::new(cce_codegraph::index::SnapshotRegistry::new()),
        }
    }

    pub fn with_shard_config(mut self, config: cce_types::ShardQueryConfig) -> Self {
        self.shard_config = config;
        self
    }

    pub fn with_snapshot_registry(
        mut self,
        registry: Arc<cce_codegraph::index::SnapshotRegistry>,
    ) -> Self {
        self.snapshot_registry = registry;
        self
    }
}
