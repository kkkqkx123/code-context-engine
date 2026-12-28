//! Processor state and builders.

use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::Mutex;

use crate::index::vector_store::MetadataStore;
use cce_config::RelationBuilderParams;
use cce_metrics::RelationMetrics;
use cce_plugin::PluginRegistry;

use crate::index::RelationSnapshotPublisher;
use crate::index::StorageCoordinator;
use cce_codegraph::index::SnapshotRegistry;

pub struct RelationUpdateProcessor {
    /// Relation backend for persistence (project_meta reads, manifest access,
    /// and the base-cache snapshot port).
    pub(crate) metadata_store: Option<MetadataStore>,
    /// Sole publisher for complete canonical snapshots.
    pub(crate) publisher: Option<Arc<dyn RelationSnapshotPublisher>>,
    /// Whether this processor is enabled
    pub(crate) enabled: bool,
    /// Whether a changed file also pulls in the files that depend on it
    pub(crate) dependency_propagation_enabled: bool,
    /// Maximum depth for dependency propagation (0 = unlimited)
    pub(crate) max_propagation_depth: usize,
    /// Upper bound for dependent-file reparsing during a single update.
    pub(crate) reparse_concurrency_limit: usize,
    /// Maximum ratio of the symbol-fingerprint scope size to the project
    /// file count before an incremental candidate is conservatively rejected
    /// (0.0 disables the check).
    pub(crate) max_fingerprint_scope_ratio: f64,
    /// Maximum number of relations retained for a rebuilt source file.
    pub(crate) max_relations_per_file: usize,
    /// Whether imports and exports are retained in relation candidates.
    pub(crate) analyze_imports: bool,
    /// Whether cross-file dependency edges are retained and propagated.
    pub(crate) track_cross_file_deps: bool,
    /// Whether standard library relations are excluded from candidates.
    pub(crate) filter_stdlib_calls: bool,
    /// Whether `SymbolExtract` plugins supply import extraction for custom
    /// languages during partial rebuilds (mirrors the full-index policy).
    pub(crate) symbol_extract_enabled: bool,
    /// Whether `RelationExtract` plugin symbols/relations enter the candidate
    /// graph (mirrors the full-index `plugin_symbols_enabled` policy).
    pub(crate) plugin_symbols_enabled: bool,
    /// Plugin registry for `RelationExtract` symbol/relation injection.
    pub(crate) plugin_registry: Option<Arc<PluginRegistry>>,
    /// Maximum directory depth for build-manifest discovery (mirrors
    /// `RelationConfig.manifest_scan_depth`).
    pub(crate) manifest_scan_depth: usize,
    /// Framework semantic extraction settings (mirrors the full-index policy).
    pub(crate) semantic: cce_config::SemanticIndexConfig,
    /// Project root for config reload
    pub(crate) project_root: Mutex<Option<PathBuf>>,
    /// Project ID for database records
    pub(crate) project_id: i64,
    /// Shared publication coordinator for the hot-update data candidate.
    pub(crate) storage: Option<Arc<StorageCoordinator>>,
    /// Process-wide registry holding the single materialized relation base
    /// and its published delta chain. Hot updates read layered views from
    /// it instead of reloading the full graph from SQLite; the publisher
    /// appends published deltas to the same registry.
    pub(crate) base_registry: Arc<SnapshotRegistry>,
    /// Shard capacity controls handed to the registry on cold loads. The
    /// first materialization of a base fixes its budgets; later loads at
    /// other epochs reuse the registered base.
    pub(crate) shard_config: cce_types::ShardQueryConfig,
    /// Refuse relation writes when no unified publisher is configured.
    pub(crate) safe_mode: bool,
    /// Relation pipeline metrics (unbounded edge-dropped counter).
    pub(crate) relation_metrics: Option<Arc<RelationMetrics>>,
    /// License header filtering configuration applied to reparsed files.
    pub(crate) license_header: cce_config::LicenseHeaderConfig,
}

impl Default for RelationUpdateProcessor {
    fn default() -> Self {
        Self::new()
    }
}

impl RelationUpdateProcessor {
    /// Create a new relation update processor
    pub fn new() -> Self {
        let params = RelationBuilderParams::default();
        Self {
            metadata_store: None,
            publisher: None,
            enabled: true,
            dependency_propagation_enabled: params.track_cross_file_deps,
            max_propagation_depth: params.max_propagation_depth,
            reparse_concurrency_limit: 8,
            max_fingerprint_scope_ratio: params.max_fingerprint_scope_ratio,
            max_relations_per_file: params.max_relations_per_file,
            analyze_imports: params.analyze_imports,
            track_cross_file_deps: params.track_cross_file_deps,
            filter_stdlib_calls: params.filter_stdlib_calls,
            symbol_extract_enabled: params.symbol_extract_enabled,
            plugin_symbols_enabled: params.plugin_symbols_enabled,
            plugin_registry: None,
            manifest_scan_depth: params.manifest_scan_depth,
            semantic: params.semantic.clone(),
            project_root: Mutex::new(None),
            project_id: 0,
            storage: None,
            base_registry: Arc::new(SnapshotRegistry::new()),
            shard_config: cce_types::ShardQueryConfig::default(),
            safe_mode: true,
            relation_metrics: None,
            license_header: cce_config::LicenseHeaderConfig::default(),
        }
    }

    /// Create a new relation update processor with build config loaded
    pub fn with_build_config(project_root: &std::path::Path) -> Self {
        let params = RelationBuilderParams::default();
        Self {
            metadata_store: None,
            publisher: None,
            enabled: true,
            dependency_propagation_enabled: params.track_cross_file_deps,
            max_propagation_depth: params.max_propagation_depth,
            reparse_concurrency_limit: 8,
            max_fingerprint_scope_ratio: params.max_fingerprint_scope_ratio,
            max_relations_per_file: params.max_relations_per_file,
            analyze_imports: params.analyze_imports,
            track_cross_file_deps: params.track_cross_file_deps,
            filter_stdlib_calls: params.filter_stdlib_calls,
            symbol_extract_enabled: params.symbol_extract_enabled,
            plugin_symbols_enabled: params.plugin_symbols_enabled,
            plugin_registry: None,
            manifest_scan_depth: params.manifest_scan_depth,
            semantic: params.semantic.clone(),
            project_root: Mutex::new(Some(project_root.to_path_buf())),
            project_id: 0,
            storage: None,
            base_registry: Arc::new(SnapshotRegistry::new()),
            shard_config: cce_types::ShardQueryConfig::default(),
            safe_mode: true,
            relation_metrics: None,
            license_header: cce_config::LicenseHeaderConfig::default(),
        }
    }

    /// Create a new relation update processor with relation-store persistence
    pub fn with_persistence(store: MetadataStore) -> Self {
        let params = RelationBuilderParams::default();
        Self {
            metadata_store: Some(store),
            publisher: None,
            enabled: true,
            dependency_propagation_enabled: params.track_cross_file_deps,
            max_propagation_depth: params.max_propagation_depth,
            reparse_concurrency_limit: 8,
            max_fingerprint_scope_ratio: params.max_fingerprint_scope_ratio,
            max_relations_per_file: params.max_relations_per_file,
            analyze_imports: params.analyze_imports,
            track_cross_file_deps: params.track_cross_file_deps,
            filter_stdlib_calls: params.filter_stdlib_calls,
            symbol_extract_enabled: params.symbol_extract_enabled,
            plugin_symbols_enabled: params.plugin_symbols_enabled,
            plugin_registry: None,
            manifest_scan_depth: params.manifest_scan_depth,
            semantic: params.semantic.clone(),
            project_root: Mutex::new(None),
            project_id: 0,
            storage: None,
            base_registry: Arc::new(SnapshotRegistry::new()),
            shard_config: cce_types::ShardQueryConfig::default(),
            safe_mode: false,
            relation_metrics: None,
            license_header: cce_config::LicenseHeaderConfig::default(),
        }
    }

    /// Create a new relation update processor with SQLite persistence and build config
    pub fn with_persistence_and_config(
        store: MetadataStore,
        project_root: &std::path::Path,
        project_id: i64,
    ) -> Self {
        let params = RelationBuilderParams::default();
        Self {
            metadata_store: Some(store),
            publisher: None,
            enabled: true,
            dependency_propagation_enabled: params.track_cross_file_deps,
            max_propagation_depth: params.max_propagation_depth,
            reparse_concurrency_limit: 8,
            max_fingerprint_scope_ratio: params.max_fingerprint_scope_ratio,
            max_relations_per_file: params.max_relations_per_file,
            analyze_imports: params.analyze_imports,
            track_cross_file_deps: params.track_cross_file_deps,
            filter_stdlib_calls: params.filter_stdlib_calls,
            symbol_extract_enabled: params.symbol_extract_enabled,
            plugin_symbols_enabled: params.plugin_symbols_enabled,
            plugin_registry: None,
            manifest_scan_depth: params.manifest_scan_depth,
            semantic: params.semantic.clone(),
            project_root: Mutex::new(Some(project_root.to_path_buf())),
            project_id,
            storage: None,
            base_registry: Arc::new(SnapshotRegistry::new()),
            shard_config: cce_types::ShardQueryConfig::default(),
            safe_mode: true,
            relation_metrics: None,
            license_header: cce_config::LicenseHeaderConfig::default(),
        }
    }

    /// Enable or disable relation hot updates.
    pub fn set_safe_mode(&mut self, enabled: bool) {
        self.safe_mode = enabled;
    }

    /// Check if safe mode is enabled.
    pub fn is_safe_mode(&self) -> bool {
        self.safe_mode
    }

    /// Set project ID
    pub fn set_project_id(&mut self, project_id: i64) {
        self.project_id = project_id;
    }

    /// Attach the shared snapshot registry that also backs the publisher
    /// and the query runtime, so one base is materialized per project.
    pub fn with_snapshot_registry(mut self, registry: Arc<SnapshotRegistry>) -> Self {
        self.base_registry = registry;
        self
    }

    /// Attach the server-owned publisher that synchronizes SQLite and runtime.
    pub fn with_publisher(mut self, publisher: Arc<dyn RelationSnapshotPublisher>) -> Self {
        self.publisher = Some(publisher);
        self.safe_mode = false;
        self
    }

    /// Attach the shared data-generation publication coordinator.
    pub fn with_storage(mut self, storage: Arc<StorageCoordinator>) -> Self {
        self.storage = Some(storage);
        self
    }

    /// Attach relation pipeline metrics (edge-dropped observability).
    pub fn with_relation_metrics(mut self, metrics: Arc<RelationMetrics>) -> Self {
        self.relation_metrics = Some(metrics);
        self
    }

    /// Attach the plugin registry used for `RelationExtract` symbol/relation
    /// injection into hot-update candidate graphs.
    pub fn with_plugin_registry(mut self, registry: Arc<PluginRegistry>) -> Self {
        self.plugin_registry = Some(registry);
        self
    }

    /// Set whether dependency propagation is enabled
    pub fn set_dependency_propagation(&mut self, enabled: bool) {
        self.dependency_propagation_enabled = enabled;
    }

    /// Set maximum propagation depth (0 = unlimited)
    pub fn set_max_propagation_depth(&mut self, depth: usize) {
        self.max_propagation_depth = depth;
    }

    /// Set the maximum number of dependent files reparsed concurrently.
    pub fn set_reparse_concurrency_limit(&mut self, limit: usize) {
        self.reparse_concurrency_limit = limit.max(1);
    }
}
