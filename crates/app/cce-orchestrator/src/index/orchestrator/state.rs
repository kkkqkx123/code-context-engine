//! Orchestrator state and per-run context.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use cce_codegraph::index::LayeredSnapshotIndex;
use cce_config::{BatchConfig, RelationConfig, SummaryConfig};
use cce_export::NlDocumentExporter;
use cce_llm::ChatConfig;
use cce_llm_client::SuiteChatClient;
use cce_metrics::MetricsRegistry;
use cce_metrics::ProgressTracker;
use cce_metrics::{IndexQualityMetrics, ScannerMetrics};
use cce_parser::summary::SummaryGenerator;
use cce_plugin::PluginRegistry;

use crate::CheckpointManager;
use crate::index::export_spool::ExportSpool;
use crate::index::file_indexer::FileIndexer;
use crate::index::file_processor::FileProcessor;
use crate::index::relation_build_spool::RelationBuildSpool;
use crate::index::relation_publisher::RelationSnapshotPublisher;
use crate::index::result::IndexStageTimings;
use crate::index::storage_coordinator::StorageCoordinator;
use crate::index_state::UpdateStateTracker;

pub struct IndexOrchestrator {
    pub(crate) file_processor: FileProcessor,
    pub(crate) storage: StorageCoordinator,
    pub(crate) project_id: i64,
    /// Last published full-index snapshot (read-only shared product).
    ///
    /// The full-index builder is per-round local and retired at publish, so
    /// the orchestrator retains no builder graph. Query and debug reads go
    /// through this snapshot instead of a long-lived builder.
    pub(crate) last_published_snapshot: Option<Arc<LayeredSnapshotIndex>>,
    /// Whether a full relation generation is currently being rebuilt.
    pub(crate) relation_rebuilding: AtomicBool,
    /// Operation that announced the in-flight relation rebuild.
    ///
    /// Kept so a failed rebuild can be reported to the publisher even when the
    /// failure escapes the build itself (aborted batch phase, early error).
    pub(crate) relation_rebuild_operation: Option<String>,
    pub(crate) project_fingerprint: Option<String>,
    pub(crate) summary_generator: Box<dyn SummaryGenerator>,
    /// Stored summary config (for deferred ModelEnhancedGenerator creation)
    pub(crate) summary_config: Option<SummaryConfig>,
    /// LLM client for model-enhanced generation
    pub(crate) llm_client: Option<Arc<SuiteChatClient>>,
    /// Chat completion configuration
    pub(crate) chat_config: Option<ChatConfig>,
    pub(crate) state_tracker: UpdateStateTracker,
    pub(crate) batch_config: BatchConfig,
    /// NL document exporter (optional, for export during full index)
    pub(crate) nl_exporter: Option<Arc<NlDocumentExporter>>,
    /// Progress tracker for indexing operations
    pub(crate) progress: Arc<ProgressTracker>,
    /// Progress callback (optional)
    /// Plugin registry for NL template generation
    pub(crate) plugin_registry: Option<Arc<PluginRegistry>>,
    /// Plugin registry shared with the scanner for the `FileFilter` capability.
    pub(crate) scanner_plugin_registry: Option<Arc<PluginRegistry>>,
    /// Project-specific policy for relation graph construction and querying.
    pub(crate) relation_config: RelationConfig,
    /// Global metrics registry for pipeline-level metrics
    pub(crate) metrics_registry: Option<Arc<MetricsRegistry>>,
    /// Scanner metrics for file scanning operations
    pub(crate) scanner_metrics: Option<Arc<ScannerMetrics>>,
    /// Index-quality counters for silent-loss surfaces that do not fail the batch
    pub(crate) quality_metrics: Option<Arc<IndexQualityMetrics>>,
    /// Checkpoint manager for operation progress persistence
    pub(crate) checkpoint_manager: Option<Arc<CheckpointManager>>,
    /// Publisher for final, complete relationship snapshots.
    pub(crate) relation_publisher: Option<Arc<dyn RelationSnapshotPublisher>>,
    /// Cached build-config parser from `init_relation_builder`; reused in
    /// `build_and_publish_relations` to avoid a second filesystem scan.
    pub(crate) cached_build_config: Option<cce_codegraph::BuildConfigParser>,
    /// Whether the periodic scan drives the dead-letter truncate-retry executor.
    /// Manual (CLI/API) invocation ignores this flag.
    pub(crate) dead_letter_truncate_retry: bool,
    /// Embedder input token budget (content tokens) used as the
    /// truncation threshold by the dead-letter truncate-retry executor.
    /// Derived from the embedder's effective single-item limit minus
    /// template overhead at embedder assembly unless explicitly set.
    pub(crate) embed_input_token_limit: usize,
    /// Whether `embed_input_token_limit` was set explicitly (rather than
    /// derived from the embedder); explicit values above the derived
    /// ceiling are clamped at embedder assembly.
    pub(crate) embed_limit_explicit: bool,
    /// Token estimator assembled from the embedding model. Injected into
    /// the file processor's chunking configuration at embedder assembly
    /// and reapplied whenever the processor is rebuilt from project
    /// configuration, so every pricing surface follows this project
    /// model. The coefficient default holds until assembly.
    pub(crate) token_estimator: Arc<cce_utils::token_estimation::TokenEstimator>,
    /// Provider template overhead measured under `token_estimator`.
    pub(crate) template_overhead_tokens: usize,
}

pub(crate) struct FullIndexContext {
    pub(crate) operation_id: String,
    pub(crate) file_indexer: FileIndexer,
    pub(crate) start_batch: usize,
    pub(crate) total_files: usize,
    pub(crate) total_batches: usize,
    pub(crate) relation_spool: Option<RelationBuildSpool>,
    pub(crate) export_spool: Option<ExportSpool>,
    pub(crate) errors: CappedErrors,
    pub(crate) total_indexed: usize,
    pub(crate) total_failed: usize,
    pub(crate) total_degraded: usize,
    pub(crate) total_skipped_permanent: usize,
    pub(crate) total_entities: usize,
    pub(crate) total_vectors: usize,
    pub(crate) circuit_open: bool,
    pub(crate) all_batches_completed: bool,
    pub(crate) published_relation_epoch: Option<i64>,
    pub(crate) stages: IndexStageTimings,
}

/// Cap for the per-run index error detail list.
///
/// Past the cap only the overflow counter grows, keeping the Incomplete
/// payload bounded however many files fail. The exact total stays
/// diagnosable as details plus overflow.
pub(crate) const MAX_INDEX_ERROR_DETAILS: usize = 128;

/// Bounded per-run error detail list with an exact overflow count.
///
/// Grouped in one field so recording borrows disjointly from the spool
/// borrows held across the run.
#[derive(Debug, Default)]
pub(crate) struct CappedErrors {
    pub(crate) details: Vec<String>,
    pub(crate) overflow: u64,
}

impl CappedErrors {
    /// Build from pre-context errors, counting any excess as overflow.
    pub(crate) fn from_vec(mut details: Vec<String>) -> Self {
        let overflow = details.len().saturating_sub(MAX_INDEX_ERROR_DETAILS) as u64;
        details.truncate(MAX_INDEX_ERROR_DETAILS);
        Self { details, overflow }
    }

    /// Record one error, counting instead of storing past the cap.
    pub(crate) fn push(&mut self, message: String) {
        if self.details.len() < MAX_INDEX_ERROR_DETAILS {
            self.details.push(message);
        } else {
            self.overflow += 1;
        }
    }

    /// Record a batch of errors under the same cap.
    pub(crate) fn extend<I: IntoIterator<Item = String>>(&mut self, messages: I) {
        for message in messages {
            self.push(message);
        }
    }

    /// Stored detail messages.
    pub(crate) fn details(&self) -> &[String] {
        &self.details
    }

    /// Details dropped after the cap.
    pub(crate) fn overflow(&self) -> u64 {
        self.overflow
    }

    /// Exact error total: stored details plus counted overflow.
    pub(crate) fn total(&self) -> usize {
        self.details.len() + self.overflow as usize
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.details.is_empty()
    }
}
