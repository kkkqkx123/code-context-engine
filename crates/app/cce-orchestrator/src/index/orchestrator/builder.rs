//! Orchestrator builder assembly.

use super::*;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use cce_config::modules::summary::SummaryGenerationStrategy as SummaryStrategy;
use cce_config::{
    AstToNlConfig, BatchConfig, NestProcessorConfig, RelationConfig, SummaryConfig,
    default_embed_input_token_limit,
};
use cce_export::NlDocumentExporter;
use cce_llm::ChatConfig;
use cce_llm_client::SuiteChatClient;
use cce_metrics::ProgressTracker;
use cce_metrics::{
    CallsPruneMetrics, FileProcessingMetrics, MetricsRegistry, ParserMetrics, PipelineStage,
    PipelineStageMetrics, SummaryMetrics,
};
use cce_metrics::{IndexQualityMetrics, ScannerMetrics};
use cce_parser::summary::{ModelEnhancedGenerator, RuleBasedGenerator, SummaryGenerator};
use cce_plugin::PluginRegistry;

use crate::CheckpointManager;
use crate::index::file_processor::FileProcessor;
use crate::index::relation_publisher::RelationSnapshotPublisher;
use crate::index::storage_coordinator::StorageCoordinator;
use crate::index_state::UpdateStateTracker;

impl IndexOrchestrator {
    /// Create a new index orchestrator with required project ID
    pub fn new(project_id: i64) -> Result<Self, cce_types::error::ConfigError> {
        if project_id <= 0 {
            return Err(cce_types::error::ConfigError::invalid_project_id(
                project_id,
            ));
        }
        Ok(Self {
            file_processor: FileProcessor::default().with_project_id(project_id),
            storage: StorageCoordinator::new(project_id)?,
            project_id,
            last_published_snapshot: None,
            relation_rebuilding: AtomicBool::new(false),
            relation_rebuild_operation: None,
            project_fingerprint: None,
            summary_generator: Box::new(RuleBasedGenerator::default()),
            summary_config: None,
            llm_client: None,
            chat_config: None,
            state_tracker: UpdateStateTracker::new(project_id),
            batch_config: BatchConfig::default(),
            nl_exporter: None,
            progress: Arc::new(ProgressTracker::new(0)),
            plugin_registry: None,
            scanner_plugin_registry: None,
            relation_config: RelationConfig::default(),
            metrics_registry: None,
            scanner_metrics: None,
            quality_metrics: None,
            checkpoint_manager: None,
            relation_publisher: None,
            cached_build_config: None,
            dead_letter_truncate_retry: false,
            embed_input_token_limit: default_embed_input_token_limit(),
            embed_limit_explicit: false,
            token_estimator: Arc::new(cce_utils::token_estimation::TokenEstimator::default()),
            template_overhead_tokens: 0,
        })
    }

    /// Create with custom batch configuration
    pub fn with_batch_config(
        project_id: i64,
        config: BatchConfig,
    ) -> Result<Self, cce_types::error::ConfigError> {
        if project_id <= 0 {
            return Err(cce_types::error::ConfigError::invalid_project_id(
                project_id,
            ));
        }
        let mut orchestrator = Self::new(project_id)?;
        orchestrator.batch_config = config;
        Ok(orchestrator)
    }

    /// Configure the dead-letter truncate-retry executor.
    ///
    /// `enabled` gates only the periodic scan entry point; a manual
    /// (CLI/API) invocation runs regardless. A positive
    /// `embed_input_token_limit` is the per-chunk content truncation
    /// threshold; zero keeps the threshold derived from the embedder
    /// (its effective single-item limit minus template overhead).
    pub fn with_dead_letter_config(
        mut self,
        enabled: bool,
        embed_input_token_limit: usize,
    ) -> Self {
        self.dead_letter_truncate_retry = enabled;
        if embed_input_token_limit > 0 {
            self.embed_input_token_limit = embed_input_token_limit;
            self.embed_limit_explicit = true;
        }
        self
    }

    /// Whether the periodic scan should drive the dead-letter truncate-retry executor.
    pub fn dead_letter_truncate_retry_enabled(&self) -> bool {
        self.dead_letter_truncate_retry
    }

    /// Set shared progress tracker for lock-free metrics access
    pub fn with_progress_tracker(mut self, tracker: Arc<ProgressTracker>) -> Self {
        self.progress = tracker;
        self
    }

    /// Set checkpoint manager for operation progress persistence
    pub fn with_checkpoint_manager(mut self, checkpoint_manager: Arc<CheckpointManager>) -> Self {
        if let Err(error) = self
            .state_tracker
            .set_database(checkpoint_manager.database())
        {
            // The index run proceeds, but file-level module state (dead
            // letters, truncate markers) stays in memory only and will not
            // survive a restart.
            tracing::error!(
                %error,
                "Index state tracker runs without durable projection"
            );
        }
        self.checkpoint_manager = Some(checkpoint_manager);
        self
    }

    /// Set the sole publisher for complete relationship snapshots.
    pub fn with_relation_publisher(
        mut self,
        publisher: Arc<dyn RelationSnapshotPublisher>,
    ) -> Self {
        self.relation_publisher = Some(publisher);
        self
    }
}
impl IndexOrchestrator {
    /// Set embedder
    ///
    /// The estimator and template overhead the embedder resolved travel
    /// with it into the chunking configuration, so index pricing follows
    /// the owning model even when several models coexist in-process.
    pub fn with_embedder(self, embedder: Arc<cce_llm_client::OpenAICompatibleProvider>) -> Self {
        let estimator = embedder.token_estimator();
        let overhead = embedder.template_overhead_tokens();
        // Derive the dead-letter content threshold from the model:
        // chunks truncated to it always pass local admission.
        let derived = embedder
            .effective_max_item_tokens()
            .saturating_sub(overhead)
            .max(1);
        let mut this = self.with_token_estimator(estimator, overhead);
        if this.embed_limit_explicit {
            if this.embed_input_token_limit > derived {
                tracing::warn!(
                    explicit = this.embed_input_token_limit,
                    derived,
                    "dead-letter embed limit exceeds the embedder ceiling; clamping"
                );
                this.embed_input_token_limit = derived;
            }
        } else {
            this.embed_input_token_limit = derived;
        }
        this.storage = this.storage.with_embedder(embedder);
        this
    }

    /// Inject the token estimator assembled from the embedding model.
    ///
    /// Stored on the orchestrator and pushed into the file processor;
    /// processor rebuilds from project configuration reapply it, and
    /// summary generation plus dead-letter retries price with it.
    pub fn with_token_estimator(
        mut self,
        estimator: Arc<cce_utils::token_estimation::TokenEstimator>,
        template_overhead_tokens: usize,
    ) -> Self {
        self.file_processor = self
            .file_processor
            .clone()
            .with_token_estimator(Arc::clone(&estimator), template_overhead_tokens);
        self.token_estimator = estimator;
        self.template_overhead_tokens = template_overhead_tokens;
        if let Some(config) = self.summary_config.clone() {
            self.summary_generator = self.build_generator(config);
        }
        self
    }

    /// The estimator assembled for this orchestrator's model.
    pub fn token_estimator(&self) -> Arc<cce_utils::token_estimation::TokenEstimator> {
        Arc::clone(&self.token_estimator)
    }

    /// Set BM25 client
    pub fn with_bm25_client(mut self, client: Arc<cce_storage_bm25::Bm25Client>) -> Self {
        self.storage = self.storage.with_bm25(client);
        self
    }

    /// Set vector backend directly (local or Qdrant enum dispatch)
    pub fn with_vector(mut self, store: crate::index::vector_store::VectorStore) -> Self {
        self.storage = self.storage.with_vector(store);
        self
    }

    /// Set embedded local vector store
    pub fn with_local(mut self, store: Arc<cce_storage_vector_local::LocalVectorStore>) -> Self {
        self.storage = self.storage.with_local(store);
        self
    }

    /// Set Qdrant client (wraps into the vector backend enum)
    pub fn with_qdrant_client(
        mut self,
        client: Arc<cce_storage_vector_qdrant::QdrantClient>,
    ) -> Self {
        self.storage = self.storage.with_qdrant(client);
        self
    }

    /// Set metadata store for the orchestrated pipeline.
    pub fn with_metadata_store(mut self, store: crate::index::vector_store::MetadataStore) -> Self {
        self.storage = self.storage.with_metadata_store(store);
        self
    }

    /// Set the fulltext backend through the backend enum.
    pub fn with_fulltext_store(mut self, store: crate::index::vector_store::FulltextStore) -> Self {
        self.storage = self.storage.with_fulltext_store(store);
        self
    }

    /// Set pre-processor configuration
    pub fn with_pre_processor_config(mut self, config: NestProcessorConfig) -> Self {
        self.file_processor =
            FileProcessor::with_pre_processor_config(config).with_project_id(self.project_id);
        self = self.reapply_token_estimator();
        self
    }

    /// Re-push the stored estimator into a freshly rebuilt file processor.
    fn reapply_token_estimator(mut self) -> Self {
        self.file_processor = self.file_processor.clone().with_token_estimator(
            Arc::clone(&self.token_estimator),
            self.template_overhead_tokens,
        );
        self
    }

    /// Set pre-processor and AST to NL configurations
    pub fn with_file_processor_configs(
        mut self,
        pre_config: NestProcessorConfig,
        ast_to_nl_config: &AstToNlConfig,
        license_config: &cce_config::LicenseHeaderConfig,
    ) -> Self {
        self.file_processor = FileProcessor::with_configs(pre_config, ast_to_nl_config)
            .with_license_config(license_config.clone())
            .with_project_id(self.project_id);
        self = self.reapply_token_estimator();
        self
    }

    /// Set the chunk cache capacity for the file processor.
    ///
    /// Overrides the default 100-entry LRU limit.  Must be called after
    /// `with_file_processor_configs` to take effect on the constructed
    /// `FileProcessor`.
    pub fn with_chunk_cache_size(mut self, cache_size: usize) -> Self {
        self.file_processor = self
            .file_processor
            .clone()
            .with_chunk_cache_size(cache_size);
        self
    }

    /// Set both chunk cache bounds for the file processor.
    /// Entry count 0 disables the cache; byte budget 0 means no byte
    /// limit beyond the entry limit.
    pub fn with_chunk_cache_limits(mut self, max_entries: usize, max_bytes: usize) -> Self {
        self.file_processor = self
            .file_processor
            .clone()
            .with_chunk_cache_limits(max_entries, max_bytes);
        self
    }

    /// Set summary generator configuration
    pub fn with_summary_config(mut self, config: SummaryConfig) -> Self {
        self.summary_config = Some(config.clone());
        self.summary_generator = self.build_generator(config);
        self
    }

    /// Set LLM client for model-enhanced summary generation
    ///
    /// When combined with `with_summary_config()` using `Auto` or `ModelEnhanced`,
    /// the orchestrator uses `ModelEnhancedGenerator` for per-file decisions.
    pub fn with_llm_client(
        mut self,
        llm_client: Arc<SuiteChatClient>,
        chat_config: ChatConfig,
    ) -> Self {
        self.llm_client = Some(llm_client);
        self.chat_config = Some(chat_config);
        // Rebuild strategies that can use the newly available model client.
        if let Some(config) = self.summary_config.clone()
            && matches!(
                config.strategy,
                SummaryStrategy::Auto | SummaryStrategy::ModelEnhanced
            )
        {
            self.summary_generator = self.build_generator(config);
        }
        self
    }

    /// Build the appropriate summary generator based on config and available resources
    fn build_generator(&self, config: SummaryConfig) -> Box<dyn SummaryGenerator> {
        let summary_metrics = self
            .metrics_registry
            .as_ref()
            .map(|registry| SummaryMetrics::new(registry, self.project_id));

        if matches!(
            config.strategy,
            SummaryStrategy::Auto | SummaryStrategy::ModelEnhanced
        ) && let (Some(client), Some(chat_cfg)) = (&self.llm_client, &self.chat_config)
        {
            let mut generator =
                ModelEnhancedGenerator::with_config(client.clone(), chat_cfg.clone(), config)
                    .with_token_estimator(Arc::clone(&self.token_estimator));

            if let Some(metrics) = summary_metrics.as_ref().cloned() {
                generator = generator.with_metrics(metrics);
            }

            return Box::new(generator);
        }
        let mut generator = RuleBasedGenerator::with_config(config)
            .with_token_estimator(Arc::clone(&self.token_estimator));
        if let Some(metrics) = summary_metrics {
            generator = generator.with_metrics(metrics);
        }
        Box::new(generator)
    }

    /// Apply project relation graph construction policies.
    pub fn with_relation_config(mut self, config: RelationConfig) -> Self {
        self.relation_config = config;
        self
    }

    /// Set global metrics registry and inject metrics into all components
    pub fn with_metrics_registry(mut self, registry: Arc<MetricsRegistry>) -> Self {
        // Inject parser metrics into the file processor
        let parser_metrics = ParserMetrics::new(&registry, self.project_id);
        self.file_processor = self.file_processor.with_parser_metrics(parser_metrics);

        // Inject pipeline stage metrics for grouper/converter/chunker
        self.file_processor = self
            .file_processor
            .with_grouper_metrics(PipelineStageMetrics::new(
                &registry,
                PipelineStage::Grouper,
                self.project_id,
            ))
            .with_converter_metrics(PipelineStageMetrics::new(
                &registry,
                PipelineStage::Converter,
                self.project_id,
            ))
            .with_chunker_metrics(PipelineStageMetrics::new(
                &registry,
                PipelineStage::Chunker,
                self.project_id,
            ));

        // Inject scanner metrics for file scanning operations
        self.scanner_metrics = Some(ScannerMetrics::new(&registry, self.project_id));

        // Inject index-quality counters, shared with the storage coordinator
        let quality_metrics = IndexQualityMetrics::new(&registry, self.project_id);
        self.storage = self.storage.with_quality_metrics(quality_metrics.clone());
        self.quality_metrics = Some(quality_metrics);

        // Inject file-level end-to-end processing metrics
        let file_processing_metrics = FileProcessingMetrics::new(&registry, self.project_id);
        self.file_processor = self
            .file_processor
            .with_file_processing_metrics(file_processing_metrics);

        // Inject `calls:` prune counters for the converter stage
        let calls_prune_metrics = CallsPruneMetrics::new(&registry, self.project_id);
        self.file_processor = self
            .file_processor
            .with_calls_prune_metrics(calls_prune_metrics);

        self.metrics_registry = Some(registry);
        if let Some(config) = self.summary_config.clone() {
            self.summary_generator = self.build_generator(config);
        }
        self
    }

    /// Set vector backend (Qdrant branch shim, prefer `with_vector`)
    pub fn with_qdrant(mut self, client: Arc<cce_storage_vector_qdrant::QdrantClient>) -> Self {
        self.storage = self.storage.with_qdrant(client);
        self
    }

    /// Set BM25 client
    pub fn with_bm25(mut self, client: Arc<cce_storage_bm25::Bm25Client>) -> Self {
        self.storage = self.storage.with_bm25(client);
        self
    }

    /// Set NL document exporter for export during full index
    pub fn with_nl_exporter(mut self, exporter: Arc<NlDocumentExporter>) -> Self {
        self.nl_exporter = Some(exporter);
        self
    }

    /// Set project fingerprint for cache isolation
    pub fn with_project_fingerprint(mut self, fingerprint: String) -> Self {
        self.project_fingerprint = Some(fingerprint.clone());
        self.storage = self.storage.with_project_group_id(fingerprint);
        self
    }

    /// Set plugin registry for NL template generation
    pub fn with_plugin_registry(mut self, plugin_registry: Arc<PluginRegistry>) -> Self {
        self.plugin_registry = Some(plugin_registry.clone());
        self.scanner_plugin_registry = Some(plugin_registry.clone());
        // Pass to file processor
        self.file_processor = self.file_processor.with_plugin_registry(plugin_registry);
        self
    }
}
