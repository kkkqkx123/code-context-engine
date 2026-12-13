//! Index orchestrator for coordinating indexing operations
//!
//! This module provides high-level indexing coordination that orchestrates
//! the complete indexing workflow: scan → parse → convert → embed → store.
//!
//! # Batch Processing Architecture
//!
//! The orchestrator uses a batch processing model to control memory usage:
//!
//! ```text
//! Scan (all files) → Split into batches → Process batch → Store immediately → Release memory
//!                                                  ↓
//!                                          Next batch...
//! ```
//!
//! This ensures that memory usage is bounded by batch size rather than total file count.
//!
//! # Module Structure
//!
//! The orchestrator is split into phase modules so each index stage keeps its
//! own responsibility:
//!
//! - `mod.rs`: struct definition, builder assembly, `execute()` phase dispatch
//! - `checkpoint`: checkpoint recovery, hash validation, relation/export rehydration
//! - `batch`: per-batch processing and the full-index batch loop
//! - `finalize`: relation publication, NL document export, manifest activation
//! - `incremental`: single-file indexing, removal, and relation maintenance

mod batch;
mod checkpoint;
mod dead_letter;
mod finalize;
mod incremental;

pub use dead_letter::DeadLetterRetryReport;

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use cce_codegraph::IndexBuilder;
use cce_codegraph::index::LayeredSnapshotIndex;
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
    PipelineStageMetrics, RelationMetrics, SummaryMetrics,
};
use cce_metrics::{IndexQualityMetrics, ScannerMetrics};
use cce_parser::summary::{ModelEnhancedGenerator, RuleBasedGenerator, SummaryGenerator};
use cce_plugin::PluginRegistry;
use cce_scanner::ScanOptions;
use cce_types::OutputMode;

use super::super::CheckpointManager;
use super::super::error::OrchestratorError;
use super::super::index_state::UpdateStateTracker;
use super::export_spool::ExportSpool;
use super::file_indexer::FileIndexer;
use super::file_processor::FileProcessor;
use super::options::IndexOptions;
use super::relation_build_spool::RelationBuildSpool;
use super::relation_publisher::RelationSnapshotPublisher;
use super::result::{IndexExecutionOutcome, IndexResult, IndexStageTimings};
use super::storage_coordinator::StorageCoordinator;

/// Index orchestrator
///
/// Coordinates the complete indexing workflow across multiple modules
/// using batch processing for memory efficiency.
pub struct IndexOrchestrator {
    file_processor: FileProcessor,
    storage: StorageCoordinator,
    project_id: i64,
    /// Last published full-index snapshot (read-only shared product).
    ///
    /// The full-index builder is per-round local and retired at publish, so
    /// the orchestrator retains no builder graph. Query and debug reads go
    /// through this snapshot instead of a long-lived builder.
    last_published_snapshot: Option<Arc<LayeredSnapshotIndex>>,
    /// Whether a full relation generation is currently being rebuilt.
    relation_rebuilding: AtomicBool,
    /// Operation that announced the in-flight relation rebuild.
    ///
    /// Kept so a failed rebuild can be reported to the publisher even when the
    /// failure escapes the build itself (aborted batch phase, early error).
    relation_rebuild_operation: Option<String>,
    project_fingerprint: Option<String>,
    summary_generator: Box<dyn SummaryGenerator>,
    /// Stored summary config (for deferred ModelEnhancedGenerator creation)
    summary_config: Option<SummaryConfig>,
    /// LLM client for model-enhanced generation
    llm_client: Option<Arc<SuiteChatClient>>,
    /// Chat completion configuration
    chat_config: Option<ChatConfig>,
    state_tracker: UpdateStateTracker,
    batch_config: BatchConfig,
    /// NL document exporter (optional, for export during full index)
    nl_exporter: Option<Arc<NlDocumentExporter>>,
    /// Progress tracker for indexing operations
    progress: Arc<ProgressTracker>,
    /// Progress callback (optional)
    /// Plugin registry for NL template generation
    plugin_registry: Option<Arc<PluginRegistry>>,
    /// Plugin registry shared with the scanner for the `FileFilter` capability.
    scanner_plugin_registry: Option<Arc<PluginRegistry>>,
    /// Project-specific policy for relation graph construction and querying.
    relation_config: RelationConfig,
    /// Global metrics registry for pipeline-level metrics
    metrics_registry: Option<Arc<MetricsRegistry>>,
    /// Scanner metrics for file scanning operations
    scanner_metrics: Option<Arc<ScannerMetrics>>,
    /// Index-quality counters for silent-loss surfaces that do not fail the batch
    quality_metrics: Option<Arc<IndexQualityMetrics>>,
    /// Checkpoint manager for operation progress persistence
    checkpoint_manager: Option<Arc<CheckpointManager>>,
    /// Publisher for final, complete relationship snapshots.
    relation_publisher: Option<Arc<dyn RelationSnapshotPublisher>>,
    /// Cached build-config parser from `init_relation_builder`; reused in
    /// `build_and_publish_relations` to avoid a second filesystem scan.
    cached_build_config: Option<cce_codegraph::BuildConfigParser>,
    /// Whether the periodic scan drives the dead-letter truncate-retry executor.
    /// Manual (CLI/API) invocation ignores this flag.
    dead_letter_truncate_retry: bool,
    /// Embedder input token budget used as the truncation threshold by the
    /// dead-letter truncate-retry executor.
    embed_input_token_limit: usize,
}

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
    /// (CLI/API) invocation runs regardless. `embed_input_token_limit` is the
    /// per-chunk truncation threshold passed to the embedder.
    pub fn with_dead_letter_config(
        mut self,
        enabled: bool,
        embed_input_token_limit: usize,
    ) -> Self {
        self.dead_letter_truncate_retry = enabled;
        self.embed_input_token_limit = embed_input_token_limit;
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
    pub fn with_embedder(
        mut self,
        embedder: Arc<cce_llm_client::OpenAICompatibleProvider>,
    ) -> Self {
        self.storage = self.storage.with_embedder(embedder);
        self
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
                ModelEnhancedGenerator::with_config(client.clone(), chat_cfg.clone(), config);

            if let Some(metrics) = summary_metrics.as_ref().cloned() {
                generator = generator.with_metrics(metrics);
            }

            return Box::new(generator);
        }
        let mut generator = RuleBasedGenerator::with_config(config);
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

/// Mutable state shared across the phases of one full-index run.
///
/// Passed through the checkpoint, batch, and finalize phases so each stage
/// accumulates results without the orchestrator holding a single giant method.
struct FullIndexContext {
    operation_id: String,
    file_indexer: FileIndexer,
    start_batch: usize,
    total_files: usize,
    total_batches: usize,
    relation_spool: Option<RelationBuildSpool>,
    export_spool: Option<ExportSpool>,
    errors: CappedErrors,
    total_indexed: usize,
    total_failed: usize,
    total_degraded: usize,
    total_skipped_permanent: usize,
    total_entities: usize,
    total_vectors: usize,
    circuit_open: bool,
    all_batches_completed: bool,
    published_relation_epoch: Option<i64>,
    stages: IndexStageTimings,
}

/// Cap for the per-run index error detail list.
///
/// Past the cap only the overflow counter grows, keeping the Incomplete
/// payload bounded however many files fail. The exact total stays
/// diagnosable as details plus overflow.
const MAX_INDEX_ERROR_DETAILS: usize = 128;

/// Bounded per-run error detail list with an exact overflow count.
///
/// Grouped in one field so recording borrows disjointly from the spool
/// borrows held across the run.
#[derive(Debug, Default)]
struct CappedErrors {
    details: Vec<String>,
    overflow: u64,
}

impl CappedErrors {
    /// Build from pre-context errors, counting any excess as overflow.
    fn from_vec(mut details: Vec<String>) -> Self {
        let overflow = details.len().saturating_sub(MAX_INDEX_ERROR_DETAILS) as u64;
        details.truncate(MAX_INDEX_ERROR_DETAILS);
        Self { details, overflow }
    }

    /// Record one error, counting instead of storing past the cap.
    fn push(&mut self, message: String) {
        if self.details.len() < MAX_INDEX_ERROR_DETAILS {
            self.details.push(message);
        } else {
            self.overflow += 1;
        }
    }

    /// Record a batch of errors under the same cap.
    fn extend<I: IntoIterator<Item = String>>(&mut self, messages: I) {
        for message in messages {
            self.push(message);
        }
    }

    /// Stored detail messages.
    fn details(&self) -> &[String] {
        &self.details
    }

    /// Details dropped after the cap.
    fn overflow(&self) -> u64 {
        self.overflow
    }

    /// Exact error total: stored details plus counted overflow.
    fn total(&self) -> usize {
        self.details.len() + self.overflow as usize
    }

    fn is_empty(&self) -> bool {
        self.details.is_empty()
    }
}

impl IndexOrchestrator {
    /// Execute one full index run.
    ///
    /// Every terminal path of a run is settled here: a run that announced a
    /// relation rebuild but produced no generation reports the failure to the
    /// publisher, so the query runtime never stays in the updating state.
    pub async fn execute(
        &mut self,
        options: IndexOptions,
    ) -> Result<IndexResult, OrchestratorError> {
        let outcome = self.execute_index(options).await;

        // A full relation rebuild is announced before the batch phase, so any
        // exit of the run must settle it. The published path clears the flag
        // itself; a leftover flag means the rebuild never produced a
        // generation and the runtime has to leave the updating state.
        if self.relation_rebuilding() {
            let reason = match &outcome {
                Ok(result) => {
                    let errors = result.errors();
                    if errors.is_empty() {
                        "full index ended without a published relation generation".to_string()
                    } else {
                        format!(
                            "full index ended without a published relation generation: {}",
                            errors.join("; ")
                        )
                    }
                }
                Err(error) => error.to_string(),
            };
            self.settle_failed_relation_rebuild(reason).await;
        }

        outcome
    }

    /// Execute indexing with batch processing
    ///
    /// This method uses a batch processing model:
    /// 1. Scan all files first
    /// 2. Split files into batches (controlled by scan_batch_size)
    /// 3. Process each batch and store results immediately
    /// 4. Release memory before next batch
    async fn execute_index(
        &mut self,
        options: IndexOptions,
    ) -> Result<IndexResult, OrchestratorError> {
        let run_started = Instant::now();
        let mut stages = IndexStageTimings::default();
        // Baseline for the run-scoped AST truncation delta: conversion runs
        // on short-lived per-worker parsers, so the process-wide counter is
        // sampled here and the delta is recorded into the manifest at the
        // end of the run.
        let ast_truncated_before = cce_parser::parser::ast_parser::ast_truncated_subtrees();
        // Apply the configured tree limits to the batch parse path.
        // Done once per run so builder call order cannot drop them; the
        // coordinator stores the values and later clones keep them.
        self.file_processor = self
            .file_processor
            .clone()
            .with_ast_max_depth(self.batch_config.ast_max_depth)
            .with_ast_max_nodes(self.batch_config.ast_max_nodes);

        // Initialize relation builder if needed (offloaded to blocking pool)
        if options.build_relations {
            self.init_relation_builder_async(&options).await?;
        }

        let mut errors = Vec::new();

        // Ensure storage backends are ready before processing
        if let Err(e) = self.storage.initialize_vector().await {
            tracing::warn!(error = %e, "Failed to initialize vector collections, vector storage may be unavailable");
            errors.push(format!("Vector initialization failed: {}", e));
        }
        let vector_write_before = self.storage.vector_write_metrics();
        let fulltext_write_before = self.storage.fulltext_write_metrics();
        self.storage.reset_vector_stage_metrics();
        let target_epoch = self.storage.begin_full_index().await?;
        tracing::info!(
            project_id = self.project_id,
            target_epoch,
            "Started project index epoch"
        );

        // Bound the embedding stage so a wedged provider cannot hang the batch
        // loop past its checkpoint-resume window (0 keeps auto-derivation).
        self.storage
            .set_embedding_stage_timeout(self.batch_config.embedding_stage_timeout_secs);

        // ===== CHECKPOINT RECOVERY (before creating new operation) =====
        // Check if we can resume from a previous checkpoint FIRST,
        // before creating a new operation/checkpoint.
        let scan_options = self.build_scan_options(&options);
        let batch_size = self.batch_config.scan_batch_size;

        let scan_started = Instant::now();
        let (file_indexer, recovered_start_batch, operation_id) = self
            .recover_file_indexer(&options.root_dir, batch_size, &scan_options)
            .await?;
        let mut start_batch = recovered_start_batch;

        // Pass checkpoint context to storage coordinator for work-unit-level tracking
        self.storage
            .set_checkpoint_context(self.checkpoint_manager.clone(), Some(operation_id.clone()));
        self.storage.begin_project_manifest(&operation_id).await?;

        if options.build_relations {
            self.begin_relation_rebuild(&operation_id).await;
        }

        // Create file rows for the candidate epoch before summaries, entities
        // and chunks reference them. The change-detector hashes remain
        // unpublished until the project manifest is activated.
        let mut file_record_error = None;
        let manifest_batches = file_indexer.total_batches()?;
        for batch_index in 0..manifest_batches {
            let batch = match file_indexer.get_batch(batch_index) {
                Ok(batch) => batch,
                Err(error) => {
                    file_record_error = Some(error);
                    break;
                }
            };
            if let Err(error) = self.storage.ensure_file_records(&batch).await {
                file_record_error = Some(error.to_string());
                break;
            }
        }
        if let Some(error) = file_record_error {
            if let Err(manifest_error) = self
                .storage
                .fail_project_manifest(
                    &operation_id,
                    &format!("failed to publish file hashes: {error}"),
                )
                .await
            {
                tracing::error!(
                    operation_id = %operation_id,
                    error = %manifest_error,
                    "Failed to mark project manifest failed after file record publication error"
                );
            }
            return Err(OrchestratorError::index("file_records", error));
        }

        // Validate content hash for all completed batches.
        // When content hash mismatches, move the recovery boundary backwards
        // so those batches get re-processed.
        start_batch = self
            .validate_recovered_hashes(&file_indexer, &operation_id, &options, start_batch)
            .await?;
        stages.scan_ms = scan_started.elapsed().as_millis() as u64;
        stages.rss_after_scan_kb = cce_utils::rss_kb().unwrap_or(0);
        stages.rss_file_after_scan_kb = cce_utils::rss_file_kb().unwrap_or(0);

        let total_files = file_indexer.file_count()?;
        let total_batches = file_indexer.total_batches()?;

        tracing::info!(
            "Found {} files to index, processing in batches of {} (file_list_hash: {})",
            total_files,
            batch_size,
            file_indexer.file_list_hash()
        );
        if total_files == 0 {
            tracing::warn!(
                root = %options.root_dir.display(),
                extensions = ?options.extensions,
                "Scan selected no files; the index will be empty. \
                 Check that the configured extensions cover the project languages."
            );
        }

        if start_batch > 0 {
            tracing::info!(
                "Recovering from checkpoint: resuming from batch {}/{}",
                start_batch,
                total_batches
            );
        }

        let mut relation_spool = if options.build_relations {
            let transient = self.create_relation_builder()?;
            let symbols = transient.create_project_symbol_table(&options.root_dir);
            Some(
                RelationBuildSpool::new(self.project_id, &options.root_dir, symbols).map_err(
                    |error| {
                        OrchestratorError::index(
                            "relation_build_spool",
                            format!("Failed to create relation build spool: {error}"),
                        )
                    },
                )?,
            )
        } else {
            None
        };

        let export_spool = if self.nl_exporter.is_some() {
            Some(
                ExportSpool::new(self.project_id, &options.root_dir).map_err(|error| {
                    OrchestratorError::index(
                        "export_spool",
                        format!("Failed to create export spool: {error}"),
                    )
                })?,
            )
        } else {
            None
        };

        // Rehydrate only one recovered parsed file at a time. The completed
        // portion of a resumed operation must take part in the final graph,
        // but must not recreate the old all-files in-memory cache.
        if start_batch > 0 && options.build_relations {
            self.replay_recovered_relations(
                &file_indexer,
                &operation_id,
                start_batch,
                relation_spool.as_mut(),
            )
            .await?;
        }

        self.state_tracker
            .start_full_index_for_operation(
                operation_id.clone(),
                total_files,
                batch_size,
                options.root_dir.to_string_lossy().to_string(),
            )
            .await;
        if recovered_start_batch > 0 {
            self.state_tracker.restore_operation(&operation_id).await;
        }
        self.state_tracker.begin_deferred_persistence().await;

        // Determine output mode based on configured storage backends
        let output_mode = self.determine_output_mode(&options)?;
        tracing::info!("Using output mode: {:?}", output_mode);

        // The pre-context errors (at most the vector init failure) enter
        // the same capped list so every error counts toward one total.
        let mut ctx = FullIndexContext {
            operation_id: operation_id.clone(),
            file_indexer,
            start_batch,
            total_files,
            total_batches,
            relation_spool,
            export_spool,
            errors: CappedErrors::from_vec(errors),
            total_indexed: 0,
            total_failed: 0,
            total_degraded: 0,
            total_skipped_permanent: 0,
            total_entities: 0,
            total_vectors: 0,
            circuit_open: false,
            all_batches_completed: true,
            published_relation_epoch: None,
            stages,
        };

        // Paths the scanner skipped with errors (unreadable directories,
        // unprocessable files) are silent data loss: surface every one of
        // them in the index result and keep the manifest unactivated so
        // downstream readers never mistake a partial scan for a complete one.
        for failure in ctx.file_indexer.scan_failures() {
            tracing::warn!(
                path = %failure.path.display(),
                reason = %failure.reason,
                "Scanner skipped a path with an error"
            );
            ctx.errors.push(format!(
                "Scan skipped {}: {}",
                failure.path.display(),
                failure.reason
            ));
            ctx.all_batches_completed = false;
        }

        // On resume, accumulate the chunks of batches completed in the previous
        // run so their documents are exported once at the end (they were never
        // exported because export now runs after relation finalize).
        if start_batch > 0 && self.nl_exporter.is_some() {
            self.accumulate_recovered_export(&mut ctx).await?;
        }

        // Process files in batches using FileIndexer for deterministic batch boundaries
        self.run_batch_loop(&mut ctx, &options, output_mode).await?;
        ctx.stages
            .record_vector_write_delta(vector_write_before, self.storage.vector_write_metrics());
        ctx.stages.record_fulltext_write_delta(
            fulltext_write_before,
            self.storage.fulltext_write_metrics(),
        );
        ctx.stages
            .record_vector_stage_metrics(self.storage.vector_stage_metrics());
        ctx.stages.rss_after_batches_kb = cce_utils::rss_kb().unwrap_or(0);
        ctx.stages.rss_file_after_batches_kb = cce_utils::rss_file_kb().unwrap_or(0);

        // Rebuild against one complete symbol snapshot. Parsed relation inputs
        // are replayed from the operation-local spool so peak memory remains
        // bounded by one parsed file plus the final relation index.
        let relation_started = Instant::now();
        if ctx.all_batches_completed && options.build_relations {
            self.build_and_publish_relations(&mut ctx).await?;
        }

        // Finalize relation index and wire up export enhancements in the correct order.
        // This guarantees relation data is fully resolved before derived consumers use it.
        let finalize_started = Instant::now();
        let total_relations = self.finalize_index();
        ctx.stages.finalize_index_ms = finalize_started.elapsed().as_millis() as u64;
        ctx.stages.relation_ms = relation_started.elapsed().as_millis() as u64;
        ctx.stages.rss_after_relation_kb = cce_utils::rss_kb().unwrap_or(0);
        ctx.stages.rss_file_after_relation_kb = cce_utils::rss_file_kb().unwrap_or(0);

        // Export NL documents after the relation index is finalized so
        // relation enhancement is active. Only runs when every batch succeeded
        // (the accumulated chunks reflect complete data).
        if let Some(spool) = ctx.export_spool.as_ref() {
            ctx.stages.export_spool_entries = spool.entry_count() as u64;
            ctx.stages.export_spool_bytes = spool.encoded_bytes();
        }
        let export_started = Instant::now();
        if ctx.all_batches_completed
            && ctx
                .export_spool
                .as_ref()
                .is_some_and(|spool| !spool.is_empty())
        {
            self.export_nl_documents(&mut ctx).await?;
        }
        ctx.stages.export_ms = export_started.elapsed().as_millis() as u64;

        let manifest_started = Instant::now();
        self.finalize_manifest(&mut ctx).await?;
        ctx.stages.manifest_ms = manifest_started.elapsed().as_millis() as u64;
        self.state_tracker.end_deferred_persistence().await;
        ctx.stages.rss_final_kb = cce_utils::rss_kb().unwrap_or(0);
        ctx.stages.rss_file_final_kb = cce_utils::rss_file_kb().unwrap_or(0);

        // Bound metering for the manifest: the new fields stay zero unless
        // the corresponding backend ran, so default runs keep their shape
        // and only gain counters.
        // AST depth-cap truncations during the run (batch parsing plus the
        // relation fallback path share the process-wide counter).
        ctx.stages.ast_truncated_subtrees =
            cce_parser::parser::ast_parser::ast_truncated_subtrees()
                .saturating_sub(ast_truncated_before);
        // BM25 writer heap budget: recorded so the bound choice is visible;
        // the writer itself flushes segments against this budget.
        if let Some(store) = self.storage.fulltext_store()
            && let Some(local) = store.as_local()
        {
            ctx.stages.bm25_writer_memory_budget_bytes = local.writer_memory_budget_bytes();
        }
        // Metadata disk size: the bound lives on this growth and its page
        // cache, not on heap eviction. Remote backends report zero.
        let metadata_bytes = match self.storage.metadata_store() {
            Some(cce_storage_common::metadb::MetadataBackendStore::Local(client)) => {
                client.db_file_bytes()
            }
            _ => 0,
        };
        ctx.stages.metadata_db_bytes = metadata_bytes;
        let warn_per_file = self.batch_config.metadata_size_warn_bytes_per_file;
        if warn_per_file > 0 && ctx.total_indexed > 0 {
            let per_file = metadata_bytes / ctx.total_indexed as u64;
            if per_file > warn_per_file {
                tracing::warn!(
                    metadata_bytes,
                    per_file,
                    threshold = warn_per_file,
                    "metadata database growth over the per-file warning threshold"
                );
            }
        }
        // Create result with accumulated values
        // Any collected error (scanner skips, file failures, storage faults,
        // finalize issues) makes the run Incomplete: `errors` is only exposed
        // through that variant, so a Success outcome must mean the error list
        // is genuinely empty.
        ctx.stages.error_detail_truncated = ctx.errors.overflow();
        if ctx.errors.overflow() > 0 {
            tracing::warn!(
                overflow = ctx.errors.overflow(),
                "Index error details capped; overflow counted, not stored"
            );
        }
        let outcome = if ctx.all_batches_completed && ctx.errors.is_empty() {
            IndexExecutionOutcome::Success
        } else {
            IndexExecutionOutcome::Incomplete {
                errors: ctx.errors.details().to_vec(),
            }
        };
        let result = IndexResult {
            total_files,
            indexed_files: ctx.total_indexed,
            failed_files: ctx.total_failed,
            degraded_files: ctx.total_degraded,
            skipped_permanent: ctx.total_skipped_permanent,
            total_entities: ctx.total_entities,
            total_relations,
            total_vectors: ctx.total_vectors,
            total_tokens: 0,
            circuit_open: ctx.circuit_open,
            outcome,
            elapsed_ms: run_started.elapsed().as_millis() as u64,
            stages: ctx.stages.clone(),
        };

        tracing::info!(
            "Indexing complete: {} files, {} entities, {} relations, {} vectors",
            result.indexed_files,
            result.total_entities,
            result.total_relations,
            result.total_vectors
        );

        // Mark operation checkpoint as completed after successful full index
        if ctx.all_batches_completed {
            if let Some(cm) = self.checkpoint_manager.as_ref() {
                if let Err(e) = cm.mark_operation_completed(&ctx.operation_id).await {
                    tracing::warn!(
                        error = %e,
                        operation_id = %ctx.operation_id,
                        "Failed to mark operation checkpoint as completed"
                    );
                } else {
                    tracing::info!(
                        operation_id = %ctx.operation_id,
                        "Operation checkpoint marked as completed"
                    );
                }
            }
        } else {
            tracing::warn!(
                operation_id = %ctx.operation_id,
                "Index operation remains resumable because one or more batches failed"
            );
        }

        Ok(result)
    }

    /// Initialize the relation build configuration based on project relation policies.
    ///
    /// Only the build-config parser is cached. The relation builder itself is
    /// per-round local (see `create_relation_builder`) and retired at publish,
    /// so no long-lived builder graph is retained across runs.
    async fn init_relation_builder_async(
        &mut self,
        options: &IndexOptions,
    ) -> Result<(), OrchestratorError> {
        let mut parser = cce_codegraph::BuildConfigParser::new();
        let root = options.root_dir.clone();
        let depth = self.relation_config.manifest_scan_depth;
        if let Err(error) = parser.scan_project_async(root, depth).await {
            if let Some(ref registry) = self.metrics_registry {
                let relation_metrics = RelationMetrics::new(registry, self.project_id);
                relation_metrics.config_scan_failures_total.increment();
            }
            tracing::error!(
                error = %error,
                root = %options.root_dir.display(),
                "Failed to scan build configurations during relation initialization"
            );
            return Err(OrchestratorError::index(
                "relation_build_config",
                format!("Failed to scan build configs: {error}"),
            ));
        }
        self.finish_init_relation_builder(parser)
    }

    /// Assemble a fresh per-round relation builder from cached configuration.
    ///
    /// Configuration, plugin registration, metrics, and build-system scan
    /// wiring are reused; only the target is a round-local variable instead of
    /// a resident member. The returned builder is owned by the caller and
    /// retired at publish, never cleared and reused.
    fn create_relation_builder(&self) -> Result<IndexBuilder, OrchestratorError> {
        let parser = self.cached_build_config.as_ref().ok_or_else(|| {
            OrchestratorError::index(
                "relation_build_config",
                "build config not initialized; init_relation_builder must succeed before finalize",
            )
        })?;
        let params = self.relation_config.to_builder_params();
        let mut builder = IndexBuilder::new();
        builder.auto_load_dependencies(parser);
        builder.set_filter_stdlib_calls(params.filter_stdlib_calls);
        let mut builder = if let Some(ref registry) = self.metrics_registry {
            let relation_metrics = RelationMetrics::new(registry, self.project_id);
            builder.with_metrics(relation_metrics)
        } else {
            builder
        };
        builder.set_graph_options(
            params.max_relations_per_file,
            params.analyze_imports,
            params.track_cross_file_deps,
        );
        builder.set_symbol_extract_enabled(params.symbol_extract_enabled);
        builder.set_semantic_config(&params.semantic);
        builder.with_plugin_symbols_enabled(params.plugin_symbols_enabled);
        let use_plugin_registry = params.plugin_symbols_enabled || params.symbol_extract_enabled;
        let builder = if use_plugin_registry {
            if let Some(registry) = &self.plugin_registry {
                builder.with_plugin_registry(Arc::clone(registry))
            } else {
                builder
            }
        } else {
            builder
        };
        Ok(builder)
    }

    /// Relation metrics sink for spool symbol accumulation, if configured.
    fn relation_metrics(&self) -> Option<Arc<RelationMetrics>> {
        self.metrics_registry
            .as_ref()
            .map(|registry| RelationMetrics::new(registry, self.project_id))
    }

    fn finish_init_relation_builder(
        &mut self,
        parser: cce_codegraph::BuildConfigParser,
    ) -> Result<(), OrchestratorError> {
        self.cached_build_config = Some(parser);

        // Query-only config fields have no effect on the constructed graph.
        if self.relation_config.max_call_depth != 10
            || self.relation_config.index.resolve_call_chains
        {
            tracing::debug!(
                max_call_depth = self.relation_config.max_call_depth,
                resolve_call_chains = self.relation_config.index.resolve_call_chains,
                "Relation query-only config fields have no effect during full index construction"
            );
        }
        Ok(())
    }

    /// Determine the output mode based on configured storage backends.
    ///
    /// At least one storage backend (vector or BM25) must be configured, or
    /// the NL exporter must be active (which implies Embedding text generation).
    /// Returns an error when no data path exists.
    fn determine_output_mode(
        &self,
        options: &IndexOptions,
    ) -> Result<OutputMode, OrchestratorError> {
        // Use requested mode (from options) rather than available mode (from storage clients).
        // If storage is requested but no client, warn and degrade gracefully.
        let has_vector = self.storage.has_vector();
        let has_bm25 = self.storage.has_bm25();

        let wants_vectors = options.store_vectors;
        let wants_bm25 = options.store_bm25;

        if wants_vectors && !has_vector {
            tracing::warn!(
                "store_vectors is true but no vector backend configured. \
                 Embeddings will be generated but not stored."
            );
        }
        if wants_bm25 && !has_bm25 {
            tracing::warn!(
                "store_bm25 is true but no BM25 client configured. \
                 BM25 indexes will not be built."
            );
        }

        // When NL exporter is configured, we must generate Embedding text
        // (BM25 text is keyword-optimized and unsuitable for export descriptions)
        if self.nl_exporter.is_some() {
            return Ok(if has_bm25 && wants_bm25 {
                OutputMode::Both
            } else {
                OutputMode::Embedding
            });
        }

        // Decide output mode based on what's requested and what's available.
        // Embedding mode is always available (just generate embeddings).
        match (has_vector && wants_vectors, has_bm25 && wants_bm25) {
            (true, true) => Ok(OutputMode::Both),
            (true, false) => Ok(OutputMode::Embedding),
            (false, true) => Ok(OutputMode::Bm25),
            (false, false) => {
                // No storage configured: generate embeddings only.
                // This is valid for benchmark data generation, testing without storage, etc.
                // Warn so a misconfigured production run cannot silently burn embedding
                // calls while nothing is queryable afterwards.
                tracing::warn!(
                    "No storage backend configured. Generating embeddings only (no storage)."
                );
                Ok(OutputMode::Embedding)
            }
        }
    }

    /// Build scan options from index options
    fn build_scan_options(&self, options: &IndexOptions) -> ScanOptions {
        options.to_scan_options()
    }

    /// Get the state tracker for querying index state
    pub fn state_tracker(&self) -> &UpdateStateTracker {
        &self.state_tracker
    }

    /// Get current index state report
    pub async fn get_state_report(&self) -> crate::index_state::IndexStateReport {
        self.state_tracker.get_report().await
    }

    /// Check if indexing operation is complete
    pub async fn is_complete(&self) -> bool {
        self.state_tracker.all_complete().await
    }

    /// Get files that can be resumed (for resumable indexing)
    pub async fn get_resumable_files(&self) -> Vec<std::path::PathBuf> {
        self.state_tracker
            .get_resumable_files()
            .await
            .into_iter()
            .map(|s| std::path::PathBuf::from(s.file_path))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_orchestrator_creation() {
        let _orchestrator = IndexOrchestrator::new(1).expect("failed to create IndexOrchestrator");
    }

    #[test]
    fn test_batch_config_presets() {
        let config = BatchConfig::small_project();
        assert!(config.scan_batch_size < 100);

        let config = BatchConfig::large_project();
        assert!(config.scan_batch_size > 100);
    }

    #[test]
    fn capped_errors_keep_exact_total_past_the_cap() {
        let mut errors = CappedErrors::from_vec(vec!["early".to_string()]);
        assert_eq!(errors.total(), 1);
        assert_eq!(errors.overflow(), 0);
        for index in 0..(MAX_INDEX_ERROR_DETAILS + 50) {
            errors.push(format!("failure {index}"));
        }
        assert_eq!(errors.details().len(), MAX_INDEX_ERROR_DETAILS);
        assert_eq!(errors.overflow(), 51);
        assert_eq!(errors.total(), MAX_INDEX_ERROR_DETAILS + 51);
        assert!(!errors.is_empty());
    }

    #[test]
    fn capped_errors_extend_counts_overflow_without_storing() {
        let mut errors = CappedErrors::default();
        errors.extend((0..(MAX_INDEX_ERROR_DETAILS + 7)).map(|i| format!("e{i}")));
        assert_eq!(errors.details().len(), MAX_INDEX_ERROR_DETAILS);
        assert_eq!(errors.overflow(), 7);
        assert_eq!(errors.total(), MAX_INDEX_ERROR_DETAILS + 7);
    }

    #[test]
    fn capped_errors_from_vec_truncates_pre_context_excess() {
        let seed: Vec<String> = (0..(MAX_INDEX_ERROR_DETAILS + 3))
            .map(|i| format!("seed {i}"))
            .collect();
        let errors = CappedErrors::from_vec(seed);
        assert_eq!(errors.details().len(), MAX_INDEX_ERROR_DETAILS);
        assert_eq!(errors.overflow(), 3);
        assert_eq!(errors.total(), MAX_INDEX_ERROR_DETAILS + 3);
    }
}
