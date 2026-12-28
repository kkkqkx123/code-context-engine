use super::*;
use cce_config::{AstToNlConfig, LicenseHeaderConfig, NestProcessorConfig, Settings};
use cce_metrics::{CallsPruneMetrics, FileProcessingMetrics, ParserMetrics, PipelineStageMetrics};
use cce_parser::ast_to_nl::AstToNlConverter;
use cce_parser::ast_to_nl::chunker::GroupChunker;
use cce_parser::document::PipelineRouter;
use cce_parser::grouper::PreprocessingPipeline;
use cce_parser::parser::ParseCoordinator;
use cce_plugin::PluginRegistry;
use std::sync::{Arc, Mutex};
use tokio::sync::RwLock;

impl FileProcessor {
    /// Create a new file processor with default configuration
    pub fn new() -> Self {
        Self::with_config(&AstToNlConfig::default())
    }

    /// Create a file processor from initialized Settings
    ///
    /// Returns an error if Settings has not been initialized.
    pub fn from_settings() -> Result<Self, cce_types::error::ConfigError> {
        let config = Settings::ast_to_nl()?;
        Ok(Self::with_config(&config).with_license_config(Settings::license_header()?))
    }

    /// Apply the license header filtering configuration to the parser
    /// components and remember it for coordinator rebuilds.
    pub fn with_license_config(mut self, config: LicenseHeaderConfig) -> Self {
        self.license_header = config.clone();
        let mut coordinator = self.coordinator.lock().unwrap_or_else(|poison| {
            tracing::warn!("Parser coordinator mutex was poisoned; recovering guard");
            poison.into_inner()
        });
        coordinator.set_license_config(config);
        drop(coordinator);
        self.clear_coordinator_pool();
        self
    }

    /// Apply the accepted AST depth to the parser components.
    ///
    /// The coordinator stores the value, so later clones of this
    /// processor keep it without reapplying.
    pub fn with_ast_max_depth(self, max_depth: usize) -> Self {
        let mut coordinator = self.coordinator.lock().unwrap_or_else(|poison| {
            tracing::warn!("Parser coordinator mutex was poisoned; recovering guard");
            poison.into_inner()
        });
        coordinator.set_ast_max_depth(max_depth);
        drop(coordinator);
        self.clear_coordinator_pool();
        self
    }

    /// Apply the accepted converted-node count to the parser components.
    ///
    /// The coordinator stores the value, so later clones of this
    /// processor keep it without reapplying.
    pub fn with_ast_max_nodes(self, max_nodes: usize) -> Self {
        let mut coordinator = self.coordinator.lock().unwrap_or_else(|poison| {
            tracing::warn!("Parser coordinator mutex was poisoned; recovering guard");
            poison.into_inner()
        });
        coordinator.set_ast_max_nodes(max_nodes);
        drop(coordinator);
        self.clear_coordinator_pool();
        self
    }

    /// Create with custom configuration
    pub fn with_config(config: &AstToNlConfig) -> Self {
        Self {
            coordinator: Arc::new(Mutex::new(ParseCoordinator::new())),
            coordinator_pool: Arc::new(Mutex::new(Vec::new())),
            pre_processor: Arc::new(PreprocessingPipeline::new()),
            converter: Arc::new(AstToNlConverter::with_config(config)),
            chunker: Arc::new(GroupChunker::new(config.chunking.clone())),
            doc_pipeline: Arc::new(PipelineRouter::new()),
            chunk_cache: Arc::new(RwLock::new(ChunkCacheState::new(
                Self::DEFAULT_CACHE_SIZE,
                Self::DEFAULT_CACHE_BYTES,
            ))),
            chunking_config: config.chunking.clone(),
            document_chunking_config: config.document_chunking.clone(),
            ast_to_nl_config: config.clone(),
            pipeline_fingerprint: cce_utils::hash::hash_serializable(&config),
            plugin_registry: None,
            parser_metrics: None,
            grouper_metrics: None,
            converter_metrics: None,
            chunker_metrics: None,
            calls_prune_metrics: None,
            file_processing_metrics: None,
            project_id: 0,
            license_header: LicenseHeaderConfig::default(),
        }
    }

    /// Create with custom pre-processor configuration
    pub fn with_pre_processor_config(pre_config: NestProcessorConfig) -> Self {
        let config = AstToNlConfig::default();
        Self {
            coordinator: Arc::new(Mutex::new(ParseCoordinator::new())),
            coordinator_pool: Arc::new(Mutex::new(Vec::new())),
            pre_processor: Arc::new(PreprocessingPipeline::with_config(pre_config)),
            converter: Arc::new(AstToNlConverter::with_config(&config)),
            chunker: Arc::new(GroupChunker::new(config.chunking.clone())),
            doc_pipeline: Arc::new(PipelineRouter::new()),
            chunk_cache: Arc::new(RwLock::new(ChunkCacheState::new(
                Self::DEFAULT_CACHE_SIZE,
                Self::DEFAULT_CACHE_BYTES,
            ))),
            pipeline_fingerprint: cce_utils::hash::hash_serializable(&config),
            chunking_config: config.chunking.clone(),
            document_chunking_config: config.document_chunking.clone(),
            ast_to_nl_config: config,
            plugin_registry: None,
            parser_metrics: None,
            grouper_metrics: None,
            converter_metrics: None,
            chunker_metrics: None,
            calls_prune_metrics: None,
            file_processing_metrics: None,
            project_id: 0,
            license_header: LicenseHeaderConfig::default(),
        }
    }

    /// Create with custom pre-processor and AST to NL configuration
    pub fn with_configs(pre_config: NestProcessorConfig, ast_to_nl_config: &AstToNlConfig) -> Self {
        Self {
            coordinator: Arc::new(Mutex::new(ParseCoordinator::new())),
            coordinator_pool: Arc::new(Mutex::new(Vec::new())),
            pre_processor: Arc::new(PreprocessingPipeline::with_config(pre_config)),
            converter: Arc::new(AstToNlConverter::with_config(ast_to_nl_config)),
            chunker: Arc::new(GroupChunker::new(ast_to_nl_config.chunking.clone())),
            doc_pipeline: Arc::new(PipelineRouter::new()),
            chunk_cache: Arc::new(RwLock::new(ChunkCacheState::new(
                Self::DEFAULT_CACHE_SIZE,
                Self::DEFAULT_CACHE_BYTES,
            ))),
            chunking_config: ast_to_nl_config.chunking.clone(),
            document_chunking_config: ast_to_nl_config.document_chunking.clone(),
            ast_to_nl_config: ast_to_nl_config.clone(),
            pipeline_fingerprint: cce_utils::hash::hash_serializable(ast_to_nl_config),
            plugin_registry: None,
            parser_metrics: None,
            grouper_metrics: None,
            converter_metrics: None,
            chunker_metrics: None,
            calls_prune_metrics: None,
            file_processing_metrics: None,
            project_id: 0,
            license_header: LicenseHeaderConfig::default(),
        }
    }

    /// Create with custom cache entry size (0 disables the chunk cache)
    pub fn with_cache_size(cache_size: usize) -> Self {
        let config = AstToNlConfig::default();
        Self {
            coordinator: Arc::new(Mutex::new(ParseCoordinator::new())),
            coordinator_pool: Arc::new(Mutex::new(Vec::new())),
            pre_processor: Arc::new(PreprocessingPipeline::new()),
            converter: Arc::new(AstToNlConverter::with_config(&config)),
            chunker: Arc::new(GroupChunker::new(config.chunking.clone())),
            doc_pipeline: Arc::new(PipelineRouter::new()),
            chunk_cache: Arc::new(RwLock::new(ChunkCacheState::new(
                cache_size,
                Self::DEFAULT_CACHE_BYTES,
            ))),
            pipeline_fingerprint: cce_utils::hash::hash_serializable(&config),
            chunking_config: config.chunking.clone(),
            document_chunking_config: config.document_chunking.clone(),
            ast_to_nl_config: config,
            plugin_registry: None,
            parser_metrics: None,
            grouper_metrics: None,
            converter_metrics: None,
            chunker_metrics: None,
            calls_prune_metrics: None,
            file_processing_metrics: None,
            project_id: 0,
            license_header: LicenseHeaderConfig::default(),
        }
    }

    /// Inject the token estimator assembled from the embedding model.
    ///
    /// Rebuilds the converter, chunker, and document pipeline around the
    /// estimator: the chunking configurations carry it for every budget
    /// decision, the converter prices its embedding text with it, and
    /// the document pipelines price group tokens with it. A plugin
    /// registry injected earlier survives the rebuild.
    pub fn with_token_estimator(
        mut self,
        estimator: Arc<cce_utils::token_estimation::TokenEstimator>,
        template_overhead_tokens: usize,
    ) -> Self {
        self.chunking_config = self
            .chunking_config
            .clone()
            .with_token_estimator(Arc::clone(&estimator), template_overhead_tokens);
        if let Some(document_chunking) = &self.document_chunking_config {
            self.document_chunking_config = Some(
                document_chunking
                    .clone()
                    .with_token_estimator(Arc::clone(&estimator), template_overhead_tokens),
            );
        }
        self.ast_to_nl_config.chunking = self.chunking_config.clone();
        self.ast_to_nl_config.document_chunking = self.document_chunking_config.clone();

        let mut converter = AstToNlConverter::with_config(&self.ast_to_nl_config);
        let mut chunker = GroupChunker::new(self.chunking_config.clone());
        if let Some(registry) = &self.plugin_registry {
            converter = converter.with_plugin_registry(Arc::clone(registry));
            chunker = chunker.with_plugin_registry(Arc::clone(registry));
        }
        self.converter = Arc::new(converter);
        self.chunker = Arc::new(chunker);
        self.doc_pipeline = Arc::new((*self.doc_pipeline).clone().with_token_estimator(estimator));
        self
    }

    /// Set the project ID for cache key isolation
    pub fn with_project_id(mut self, project_id: i64) -> Self {
        self.project_id = project_id;
        self
    }

    /// Inject a custom document pipeline router.
    ///
    /// This replaces the default global singleton and allows tests or
    /// per-project configurations to use a tailored pipeline.  The `Arc`
    /// wrapping is shared naturally by `FileProcessor: Clone`.
    pub fn with_doc_pipeline(mut self, doc_pipeline: Arc<PipelineRouter>) -> Self {
        self.doc_pipeline = doc_pipeline;
        self
    }

    /// Set the chunk cache entry capacity (0 disables the cache).
    ///
    /// Overrides the default 100-entry limit; the byte budget stays at
    /// the default unless [`Self::with_chunk_cache_limits`] is used.
    pub fn with_chunk_cache_size(mut self, cache_size: usize) -> Self {
        self.chunk_cache = Arc::new(RwLock::new(ChunkCacheState::new(
            cache_size,
            Self::DEFAULT_CACHE_BYTES,
        )));
        self
    }

    /// Set both chunk cache bounds: entry count (0 disables) and
    /// accounted bytes (0 = no byte limit beyond the entry limit).
    pub fn with_chunk_cache_limits(mut self, max_entries: usize, max_bytes: usize) -> Self {
        self.chunk_cache = Arc::new(RwLock::new(ChunkCacheState::new(max_entries, max_bytes)));
        self
    }

    /// Set plugin registry for NL template generation
    pub fn with_plugin_registry(mut self, plugin_registry: Arc<PluginRegistry>) -> Self {
        // Create new components with plugin registry
        let new_coordinator = ParseCoordinator::with_plugin_registry(plugin_registry.clone())
            .with_license_config(self.license_header.clone());
        self.coordinator = Arc::new(Mutex::new(new_coordinator));
        self.clear_coordinator_pool();

        self.pre_processor =
            Arc::new(PreprocessingPipeline::new().with_plugin_registry(plugin_registry.clone()));

        // Rebuild the converter and the chunker from the configuration the
        // processor was built with, so the project's own settings survive the
        // registry injection.
        let config = self.ast_to_nl_config.clone();
        self.converter = Arc::new(
            AstToNlConverter::with_config(&config).with_plugin_registry(plugin_registry.clone()),
        );

        self.chunker = Arc::new(
            GroupChunker::new(config.chunking.clone())
                .with_plugin_registry(plugin_registry.clone()),
        );

        self.plugin_registry = Some(plugin_registry);

        // Re-inject parser metrics if previously set, since we replaced the coordinator
        if let Some(ref metrics) = self.parser_metrics {
            self.coordinator
                .lock()
                .unwrap_or_else(|poison| {
                    tracing::warn!("Parser coordinator mutex was poisoned; recovering guard");
                    poison.into_inner()
                })
                .set_metrics(metrics.clone());
        }

        self
    }

    /// Inject parser metrics into the coordinator
    pub fn with_parser_metrics(mut self, metrics: Arc<ParserMetrics>) -> Self {
        self.coordinator
            .lock()
            .unwrap_or_else(|poison| {
                tracing::warn!("Parser coordinator mutex was poisoned; recovering guard");
                poison.into_inner()
            })
            .set_metrics(metrics.clone());
        self.clear_coordinator_pool();
        self.parser_metrics = Some(metrics);
        self
    }

    /// Inject pipeline stage metrics for grouper
    pub fn with_grouper_metrics(mut self, metrics: Arc<PipelineStageMetrics>) -> Self {
        self.grouper_metrics = Some(metrics);
        self
    }

    /// Inject pipeline stage metrics for converter
    pub fn with_converter_metrics(mut self, metrics: Arc<PipelineStageMetrics>) -> Self {
        self.converter_metrics = Some(metrics);
        self
    }

    /// Inject pipeline stage metrics for chunker
    pub fn with_chunker_metrics(mut self, metrics: Arc<PipelineStageMetrics>) -> Self {
        self.chunker_metrics = Some(metrics);
        self
    }

    /// Inject `calls:` prune counters for the converter stage
    pub fn with_calls_prune_metrics(mut self, metrics: Arc<CallsPruneMetrics>) -> Self {
        self.calls_prune_metrics = Some(metrics);
        self
    }

    /// Inject file-level end-to-end processing metrics
    pub fn with_file_processing_metrics(mut self, metrics: Arc<FileProcessingMetrics>) -> Self {
        self.file_processing_metrics = Some(metrics);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A custom pipeline injected via `with_doc_pipeline` must be used
    /// instead of the global singleton.
    #[tokio::test]
    async fn with_doc_pipeline_injects_custom_router() {
        let custom_router = Arc::new(PipelineRouter::new());
        let processor = FileProcessor::new().with_doc_pipeline(custom_router.clone());
        assert!(Arc::ptr_eq(&processor.doc_pipeline, &custom_router));
    }
}
