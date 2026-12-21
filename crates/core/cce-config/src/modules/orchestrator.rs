//! Orchestrator configuration
//!
//! This module provides configuration for the orchestrator module.

use serde::{Deserialize, Serialize};

use crate::validation::{Validate, ValidationResult};
use cce_types::error::config::ConfigValidationError;

use super::ScannerConfig;

// Re-use shared default value functions
use super::defaults::default_true;

/// Orchestrator configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrchestratorConfig {
    /// Batch processing configuration
    #[serde(default)]
    pub batch: BatchConfig,
    /// Hot update configuration
    #[serde(default)]
    pub hot_update: HotUpdateConfig,
    /// Cache configuration
    #[serde(default)]
    pub cache: CacheConfig,
    /// Indexer configuration
    #[serde(default)]
    pub indexer: IndexerConfig,
    /// Checkpoint recovery freshness window in seconds (default: 86400 = 24h)
    ///
    /// Startup recovery only replays in_progress checkpoints whose
    /// `updated_at` falls within this window; older ones are marked Failed
    /// (`last_error = "stale recovery skipped"`) instead of being replayed.
    /// The same value drives the periodic TTL cleanup of completed/failed
    /// checkpoints.
    #[serde(default = "default_checkpoint_ttl_seconds")]
    pub checkpoint_ttl_seconds: u64,
    /// Checkpoint TTL cleanup period in seconds (default: 3600 = 1h)
    ///
    /// The server runtime periodically deletes completed/failed checkpoints
    /// older than `checkpoint_ttl_seconds` on this cadence.
    #[serde(default = "default_checkpoint_cleanup_interval_secs")]
    pub checkpoint_cleanup_interval_secs: u64,
    /// Hot-update heartbeat interval in seconds (default: 60 = 1m)
    ///
    /// Long-running hot-update operations periodically refresh
    /// `checkpoint.last_heartbeat` so the stale-active cleanup
    /// (`OperationQueue::cleanup_stale_operations`) does not mistake a live
    /// operation for a crashed one. The default is one third of the cleanup
    /// cadence cap and is intentionally shorter than
    /// `heartbeat_timeout_secs` (300s) used by the queue.
    #[serde(default = "default_heartbeat_interval_secs")]
    pub heartbeat_interval_secs: u64,
    /// Dead-letter truncate-retry sweep period in seconds (default: 300 = 5m)
    ///
    /// The server runtime periodically runs the truncate-retry executor over
    /// already-cached project orchestrators on this cadence when
    /// `indexer.dead_letter_truncate_retry` is enabled.
    #[serde(default = "default_dead_letter_retry_interval_secs")]
    pub dead_letter_retry_interval_secs: u64,
}

fn default_checkpoint_ttl_seconds() -> u64 {
    86400
}

fn default_checkpoint_cleanup_interval_secs() -> u64 {
    3600
}

fn default_heartbeat_interval_secs() -> u64 {
    60
}

fn default_dead_letter_retry_interval_secs() -> u64 {
    300
}

fn default_scan_batch_size() -> usize {
    100
}

fn default_parse_concurrency() -> usize {
    10
}

fn default_process_concurrency() -> usize {
    BatchConfig::default_file_concurrency()
}

fn default_store_batch_size() -> usize {
    50
}

fn default_batch_embedding_size() -> usize {
    32
}

fn default_batch_embedding_delay_ms() -> u64 {
    // No fixed pacing by default: rate limiting is owned by the
    // embedding transport's limiter/retry stack, and a constant sleep
    // only taxes deployments that are not rate limited. Set explicitly
    // in profile presets or per-project config when pacing is needed.
    0
}

fn default_embedding_stage_timeout_secs() -> u64 {
    0
}

fn default_ast_max_depth() -> usize {
    // Mirrors the parser's compiled-in depth cap; `cce-config` must not
    // depend on the parser crate, so the value is repeated here.
    2048
}

fn default_ast_max_nodes() -> usize {
    // Mirrors the parser's compiled-in per-file node cap; see above.
    2_000_000
}

fn default_bm25_commit_documents() -> usize {
    2048
}

fn default_scan_batch_bytes() -> u64 {
    32 * 1024 * 1024
}

fn default_vector_commit_points() -> u64 {
    20_000
}

fn default_batch_stage_overlap() -> bool {
    true
}

fn default_embedding_microbatch_concurrency() -> usize {
    // Four microbatches in flight by default: embedding calls are
    // network-bound, so the sequential loop makes the vector stage the
    // floor on total indexing time. Rate-limited failures still fall
    // into the ordered deferred-retry pass, so a modest default is safe
    // against provider limits; the low-memory preset keeps 1.
    4
}

fn default_metadata_size_warn_bytes_per_file() -> u64 {
    1024 * 1024
}

impl Default for OrchestratorConfig {
    fn default() -> Self {
        Self {
            batch: BatchConfig::default(),
            hot_update: HotUpdateConfig::default(),
            cache: CacheConfig::default(),
            indexer: IndexerConfig::default(),
            checkpoint_ttl_seconds: default_checkpoint_ttl_seconds(),
            checkpoint_cleanup_interval_secs: default_checkpoint_cleanup_interval_secs(),
            heartbeat_interval_secs: default_heartbeat_interval_secs(),
            dead_letter_retry_interval_secs: default_dead_letter_retry_interval_secs(),
        }
    }
}

/// Batch processing configuration for streaming pipeline
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchConfig {
    /// Number of files to scan before yielding to callback
    /// Controls memory usage during directory scanning.
    /// Recovery cost is constant regardless of batch size (recovery always
    /// re-scans; per-batch validation happens downstream), so do not shrink
    /// this value to speed up recovery. Size it by memory budget instead.
    #[serde(default = "default_scan_batch_size")]
    pub scan_batch_size: usize,
    /// Maximum concurrent file parsing tasks
    /// Controls CPU and memory usage during parsing.
    /// Benchmarked sweet spot on comparable hardware is 8-12 workers;
    /// beyond that gains flatten. Values far outside this range deserve
    /// a second look (too low leaves CPU idle, too high only adds
    /// scheduling overhead).
    #[serde(default = "default_parse_concurrency")]
    pub parse_concurrency: usize,
    /// Maximum concurrent file processing tasks
    /// Includes entity grouping and NL conversion.
    /// CPU-bound parse/chunk work scales with the host's logical CPUs and
    /// merely flattens past them, so the default tracks the machine via
    /// [`BatchConfig::default_file_concurrency`] instead of a fixed constant.
    #[serde(default = "default_process_concurrency")]
    pub process_concurrency: usize,
    /// Number of chunks to accumulate before storing
    /// Controls memory during chunking phase
    #[serde(default = "default_store_batch_size")]
    pub store_batch_size: usize,
    /// Number of texts to send per embedding API call
    /// Should match API token limits (typically 32-64)
    #[serde(default = "default_batch_embedding_size")]
    pub embedding_batch_size: usize,
    /// Milliseconds to sleep between embedding batches
    /// Helps avoid API rate limits
    #[serde(default = "default_batch_embedding_delay_ms")]
    pub embedding_batch_delay_ms: u64,
    /// Wall-clock deadline for one embedding stage pass, in seconds.
    /// 0 means auto-derive: microbatch count x per-microbatch retry budget.
    #[serde(default = "default_embedding_stage_timeout_secs")]
    pub embedding_stage_timeout_secs: u64,
    /// Resident-set threshold in KiB that arms conditional `malloc_trim`
    /// at batch gaps (0 disables, default).
    ///
    /// The batch phase leaves transient high-water allocations parked in
    /// the allocator; when sampled RSS stays above this threshold the
    /// orchestrator asks the allocator to return freed pages to the OS
    /// between batches. Pure reclamation timing: no data structure or
    /// counting changes, and the default keeps the previous behavior.
    #[serde(default)]
    pub arena_trim_rss_threshold_kb: u64,
    /// Per-file metadata growth warning threshold in bytes (1MiB by default).
    ///
    /// When set, the run warns if the metadata database size per indexed
    /// file exceeds the threshold. The bound lives on this disk growth and
    /// its page cache, never on heap eviction of correct data.
    #[serde(default = "default_metadata_size_warn_bytes_per_file")]
    pub metadata_size_warn_bytes_per_file: u64,
    /// Maximum tree depth accepted by AST conversion (0 keeps only roots).
    ///
    /// The default mirrors the parser's compiled-in cap; ordinary sources
    /// never approach it. Lowering it only routes deeper subtrees into the
    /// counted truncation path, never into an abort. A zero value keeps
    /// only root nodes and is accepted as an explicit opt-in.
    #[serde(default = "default_ast_max_depth")]
    pub ast_max_depth: usize,
    /// Maximum AST nodes converted per file (0 truncates all non-root output).
    ///
    /// Width counterpart of the depth cap: wide inputs (giant generated
    /// files, huge flat expressions) carry unbounded node counts with
    /// nested owned text per node. Over-limit subtrees are skipped and
    /// counted, reusing the truncation accounting. The default is high
    /// enough to leave ordinary and pathological-but-indexable inputs
    /// untouched; only synthetic extremes trip it.
    #[serde(default = "default_ast_max_nodes")]
    pub ast_max_nodes: usize,
    /// Source-byte budget per processing wave (32MiB by default).
    ///
    /// A manifest batch is processed in waves cut by accumulated source
    /// bytes so the in-flight expansion (parse trees plus owned text per
    /// node) stays bounded no matter how uneven file sizes are. A single
    /// oversized file always forms its own wave and is never split.
    /// Checkpoint granularity stays at the manifest batch, so recovery
    /// cost is unchanged.
    #[serde(default = "default_scan_batch_bytes")]
    pub scan_batch_bytes: u64,
    /// BM25 staged-document threshold that forces a deferred commit.
    ///
    /// Matches the historical cadence by default. Lowering it flushes
    /// segments more often (smaller writer peak, more merge work);
    /// raising it does the opposite. Documented collection is identical
    /// either way; merge time records the tradeoff.
    #[serde(default = "default_bm25_commit_documents")]
    pub bm25_commit_documents: usize,
    /// Resident-set ceiling in KiB that arms the batch-gap governor
    /// (0 disables, default).
    ///
    /// When sampled RSS stays above this threshold the orchestrator
    /// reclaims allocator pages, warns, and counts the action. Only
    /// correctness-preserving actions run here: reclamation timing and
    /// accounting, never data eviction.
    #[serde(default)]
    pub rss_ceiling_kb: u64,
    /// Staged-vector bound in points that forces a deferred commit
    /// (20000 by default).
    ///
    /// The deferred queues drain when the BM25 document cadence fires;
    /// a vector-dense batch with sparse BM25 content would otherwise
    /// grow the staged-vector queue for the whole manifest batch. When
    /// this bound is set, reaching it forces the same deferred commit
    /// the BM25 cadence triggers, so every in-memory queue has a bound
    /// with a force-commit overflow policy.
    #[serde(default = "default_vector_commit_points")]
    pub vector_commit_points: u64,
    /// Overlap the vector, fulltext and summary stages of one batch.
    ///
    /// The three stages only share read-only inputs once entity rows and
    /// the entity-id map are ready, so their heavy work (embedding calls,
    /// fulltext staging, summary generation) can run concurrently while
    /// state marking, error accounting and commit boundaries stay
    /// sequential. Disabled keeps the historical strictly sequential order.
    #[serde(default = "default_batch_stage_overlap")]
    pub batch_stage_overlap: bool,
    /// Maximum embedding microbatches in flight within one vector stage.
    ///
    /// 1 keeps the sequential microbatch loop with an
    /// inter-batch delay between calls. Higher values dispatch microbatch
    /// embedding calls concurrently (bounded by this number) while
    /// persistence and the deferred retry pass stay ordered, so work-unit
    /// bookkeeping and commit boundaries are unchanged. Effective call
    /// rate scales with this value; keep it modest against provider
    /// rate limits.
    #[serde(default = "default_embedding_microbatch_concurrency")]
    pub embedding_microbatch_concurrency: usize,
}

impl Default for BatchConfig {
    fn default() -> Self {
        Self {
            scan_batch_size: 100,
            parse_concurrency: 10,
            process_concurrency: Self::default_file_concurrency(),
            store_batch_size: 50,
            embedding_batch_size: 32,
            embedding_batch_delay_ms: 0,
            embedding_stage_timeout_secs: 0,
            arena_trim_rss_threshold_kb: 0,
            metadata_size_warn_bytes_per_file: default_metadata_size_warn_bytes_per_file(),
            ast_max_depth: default_ast_max_depth(),
            ast_max_nodes: default_ast_max_nodes(),
            scan_batch_bytes: default_scan_batch_bytes(),
            bm25_commit_documents: default_bm25_commit_documents(),
            rss_ceiling_kb: 0,
            vector_commit_points: default_vector_commit_points(),
            batch_stage_overlap: default_batch_stage_overlap(),
            embedding_microbatch_concurrency: default_embedding_microbatch_concurrency(),
        }
    }
}

impl BatchConfig {
    /// Default file-processing concurrency derived from the host's logical
    /// CPU count. CPU-bound parse/chunk work scales with cores and merely
    /// flattens past them, so the default tracks the machine instead of a
    /// fixed constant. The fallback covers containers where the count is
    /// unavailable.
    pub fn default_file_concurrency() -> usize {
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(8)
            .max(1)
    }
}

impl Validate for BatchConfig {
    fn validate_structured(&self) -> ValidationResult {
        let mut errors = Vec::new();

        if self.scan_batch_size == 0 {
            errors.push(ConfigValidationError::invalid_field(
                "scan_batch_size",
                "must be greater than 0",
            ));
        }
        if self.parse_concurrency == 0 {
            errors.push(ConfigValidationError::invalid_field(
                "parse_concurrency",
                "must be greater than 0",
            ));
        }
        if self.process_concurrency == 0 {
            errors.push(ConfigValidationError::invalid_field(
                "process_concurrency",
                "must be greater than 0",
            ));
        }
        if self.store_batch_size == 0 {
            errors.push(ConfigValidationError::invalid_field(
                "store_batch_size",
                "must be greater than 0",
            ));
        }
        if self.embedding_microbatch_concurrency == 0 {
            errors.push(ConfigValidationError::invalid_field(
                "embedding_microbatch_concurrency",
                "must be greater than 0",
            ));
        }
        if self.embedding_batch_size == 0 {
            errors.push(ConfigValidationError::invalid_field(
                "embedding_batch_size",
                "must be greater than 0",
            ));
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(ConfigValidationError::multiple(errors))
        }
    }
}

impl BatchConfig {
    /// Create config optimized for small projects (< 100 files)
    pub fn small_project() -> Self {
        Self {
            scan_batch_size: 50,
            parse_concurrency: 5,
            process_concurrency: 3,
            store_batch_size: 25,
            embedding_batch_size: 32,
            embedding_batch_delay_ms: 50,
            embedding_stage_timeout_secs: 0,
            arena_trim_rss_threshold_kb: 0,
            metadata_size_warn_bytes_per_file: default_metadata_size_warn_bytes_per_file(),
            ast_max_depth: default_ast_max_depth(),
            ast_max_nodes: default_ast_max_nodes(),
            scan_batch_bytes: default_scan_batch_bytes(),
            bm25_commit_documents: default_bm25_commit_documents(),
            rss_ceiling_kb: 0,
            vector_commit_points: default_vector_commit_points(),
            batch_stage_overlap: default_batch_stage_overlap(),
            embedding_microbatch_concurrency: default_embedding_microbatch_concurrency(),
        }
    }

    /// Create config optimized for large projects (> 10000 files)
    pub fn large_project() -> Self {
        Self {
            scan_batch_size: 200,
            parse_concurrency: 20,
            process_concurrency: 10,
            store_batch_size: 100,
            embedding_batch_size: 64,
            embedding_batch_delay_ms: 200,
            embedding_stage_timeout_secs: 0,
            arena_trim_rss_threshold_kb: 0,
            metadata_size_warn_bytes_per_file: default_metadata_size_warn_bytes_per_file(),
            ast_max_depth: default_ast_max_depth(),
            ast_max_nodes: default_ast_max_nodes(),
            scan_batch_bytes: default_scan_batch_bytes(),
            bm25_commit_documents: default_bm25_commit_documents(),
            rss_ceiling_kb: 0,
            vector_commit_points: default_vector_commit_points(),
            batch_stage_overlap: default_batch_stage_overlap(),
            embedding_microbatch_concurrency: default_embedding_microbatch_concurrency(),
        }
    }

    /// Create config for low-memory environments
    pub fn low_memory() -> Self {
        Self {
            scan_batch_size: 20,
            parse_concurrency: 3,
            process_concurrency: 2,
            store_batch_size: 10,
            embedding_batch_size: 16,
            embedding_batch_delay_ms: 150,
            embedding_stage_timeout_secs: 0,
            arena_trim_rss_threshold_kb: 0,
            metadata_size_warn_bytes_per_file: default_metadata_size_warn_bytes_per_file(),
            ast_max_depth: default_ast_max_depth(),
            ast_max_nodes: default_ast_max_nodes(),
            scan_batch_bytes: 8 * 1024 * 1024,
            bm25_commit_documents: default_bm25_commit_documents(),
            rss_ceiling_kb: 0,
            vector_commit_points: 5_000,
            batch_stage_overlap: false,
            embedding_microbatch_concurrency: 1,
        }
    }

    /// Balanced preset with a bounded concurrency ceiling.
    pub fn balanced_project() -> Self {
        Self {
            process_concurrency: Self::default_file_concurrency().min(12),
            ..Self::default()
        }
    }

    /// High-throughput preset for dedicated indexing nodes.
    pub fn high_throughput_project() -> Self {
        Self {
            scan_batch_size: 200,
            parse_concurrency: 20,
            process_concurrency: Self::default_file_concurrency().min(24),
            store_batch_size: 100,
            embedding_batch_size: 64,
            ..Self::default()
        }
    }
}

/// Hot update configuration (user-configurable)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HotUpdateConfig {
    /// Enable hot update
    #[serde(default = "default_hot_update_enabled")]
    pub enabled: bool,
    /// Debounce configuration
    #[serde(default)]
    pub debounce: DebounceConfig,
    /// Scanner configuration for file discovery during hot updates
    /// None means inherit the global default scanner configuration.
    /// Some(config) overrides scanning behavior for incremental updates vs initial indexing.
    #[serde(default)]
    pub scanner: Option<ScannerConfig>,
    /// Whether to build relations during hot update.
    ///
    /// This flag controls whether the hot-update processor maintains the
    /// relation index when files change. It works in conjunction with:
    /// - `IndexerConfig.build_relations`: Global switch for relation indexing
    /// - `RelationConfig.index.enabled`: Feature-level switch for relations
    ///
    /// The effective flag is: `relation.index.enabled && indexer.build_relations && hot_update.build_relations`
    ///
    /// This allows independent control over full-index vs hot-update relation
    /// building. For example, you can disable relation updates during hot-reload
    /// while still building relations during full index.
    #[serde(default = "default_true")]
    pub build_relations: bool,
    /// Whether to store vectors (embeddings) during update
    #[serde(default = "default_true")]
    pub store_vectors: bool,
    /// Whether to store in BM25 index during update
    #[serde(default = "default_true")]
    pub store_bm25: bool,
    /// Batch size for file processing (number of files to process together)
    #[serde(default = "default_batch_size")]
    pub batch_size: usize,
    /// Batch size for embedding storage (number of chunks per API call)
    #[serde(default = "default_embedding_batch_size")]
    pub embedding_batch_size: usize,
    /// Batch size for storage operations (number of chunks to store together)
    #[serde(default = "default_storage_batch_size")]
    pub storage_batch_size: usize,
    /// File watch configuration
    #[serde(default)]
    pub file_watch: FileWatchConfig,
}

impl Validate for HotUpdateConfig {
    fn validate_structured(&self) -> ValidationResult {
        let mut errors = Vec::new();

        if self.batch_size == 0 {
            errors.push(ConfigValidationError::invalid_field(
                "batch_size",
                "must be greater than 0",
            ));
        }
        if self.embedding_batch_size == 0 {
            errors.push(ConfigValidationError::invalid_field(
                "embedding_batch_size",
                "must be greater than 0",
            ));
        }
        if self.storage_batch_size == 0 {
            errors.push(ConfigValidationError::invalid_field(
                "storage_batch_size",
                "must be greater than 0",
            ));
        }
        if let Err(e) = self.debounce.validate_structured() {
            errors.push(e);
        }
        if let Err(e) = self.file_watch.validate_structured() {
            errors.push(e);
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(ConfigValidationError::multiple(errors))
        }
    }
}

impl Default for HotUpdateConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            debounce: DebounceConfig::default(),
            scanner: None,
            build_relations: true,
            store_vectors: true,
            store_bm25: true,
            batch_size: 10,
            embedding_batch_size: 32,
            storage_batch_size: 50,
            file_watch: FileWatchConfig::default(),
        }
    }
}

/// File watch configuration
///
/// Note: Debounce is configured separately in HotUpdateConfig::debounce
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileWatchConfig {
    /// Enable file watching
    pub enabled: bool,
    /// Event storm threshold (events per second)
    pub event_threshold: usize,
    /// Fallback scan interval in seconds (when degraded)
    pub fallback_interval_secs: u64,
    /// Verification interval in seconds
    pub verification_interval_secs: u64,
    /// Watch configuration files
    pub watch_config_files: bool,
    /// Storm duration threshold (seconds) - how long storm must persist before switching
    #[serde(default = "default_storm_duration_secs")]
    pub storm_duration_secs: u64,
    /// Recovery threshold (events per second) - threshold to switch back to file watch
    #[serde(default = "default_recovery_threshold")]
    pub recovery_threshold: usize,
    /// Recovery duration threshold (seconds) - how long recovery must persist
    #[serde(default = "default_recovery_duration_secs")]
    pub recovery_duration_secs: u64,
}

fn default_storm_duration_secs() -> u64 {
    10
}
fn default_recovery_threshold() -> usize {
    50
}
fn default_recovery_duration_secs() -> u64 {
    30
}

// Default value functions for HotUpdateConfig
fn default_hot_update_enabled() -> bool {
    true
}
fn default_batch_size() -> usize {
    10
}
fn default_embedding_batch_size() -> usize {
    32
}
fn default_storage_batch_size() -> usize {
    50
}

impl Validate for FileWatchConfig {
    fn validate_structured(&self) -> ValidationResult {
        let mut errors = Vec::new();

        if self.event_threshold == 0 {
            errors.push(ConfigValidationError::invalid_field(
                "event_threshold",
                "must be greater than 0",
            ));
        }
        if self.fallback_interval_secs == 0 {
            errors.push(ConfigValidationError::invalid_field(
                "fallback_interval_secs",
                "must be greater than 0",
            ));
        }
        if self.verification_interval_secs == 0 {
            errors.push(ConfigValidationError::invalid_field(
                "verification_interval_secs",
                "must be greater than 0",
            ));
        }
        if self.storm_duration_secs == 0 {
            errors.push(ConfigValidationError::invalid_field(
                "storm_duration_secs",
                "must be greater than 0",
            ));
        }
        if self.recovery_duration_secs == 0 {
            errors.push(ConfigValidationError::invalid_field(
                "recovery_duration_secs",
                "must be greater than 0",
            ));
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(ConfigValidationError::multiple(errors))
        }
    }
}

impl Default for FileWatchConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            event_threshold: 100,
            fallback_interval_secs: 30,
            verification_interval_secs: 600,
            watch_config_files: true,
            storm_duration_secs: 10,
            recovery_threshold: 50,
            recovery_duration_secs: 30,
        }
    }
}

/// Debounce configuration
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct DebounceConfig {
    /// Short interval when changes are pending in seconds (default: 30)
    pub pending_interval_secs: u64,
    /// Maximum time to wait after a change before triggering in seconds (default: 300)
    pub max_wait_time_secs: u64,
}

impl Validate for DebounceConfig {
    fn validate_structured(&self) -> ValidationResult {
        let mut errors = Vec::new();

        if self.pending_interval_secs == 0 {
            errors.push(ConfigValidationError::invalid_field(
                "pending_interval_secs",
                "must be greater than 0",
            ));
        }
        if self.max_wait_time_secs == 0 {
            errors.push(ConfigValidationError::invalid_field(
                "max_wait_time_secs",
                "must be greater than 0",
            ));
        }
        if self.pending_interval_secs > self.max_wait_time_secs {
            errors.push(ConfigValidationError::dependency_conflict(
                "pending_interval_secs cannot be greater than max_wait_time_secs",
            ));
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(ConfigValidationError::multiple(errors))
        }
    }
}

impl Default for DebounceConfig {
    fn default() -> Self {
        Self {
            pending_interval_secs: 30, // 30 seconds
            max_wait_time_secs: 300,   // 5 minutes
        }
    }
}

/// Cache configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheConfig {
    /// Maximum number of files to cache chunk results
    #[serde(default = "default_chunk_cache_size")]
    pub chunk_cache_size: usize,
    /// Whether caching is enabled
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_chunk_cache_size() -> usize {
    100
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            chunk_cache_size: 100,
            enabled: true,
        }
    }
}

/// Indexer configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexerConfig {
    /// File extensions to include in indexing
    #[serde(default = "default_extensions")]
    pub extensions: Vec<String>,
    /// Directories to exclude from indexing
    #[serde(default = "default_exclude_dirs")]
    pub exclude_dirs: Vec<String>,
    /// Store in vector database
    #[serde(default = "default_true")]
    pub store_vectors: bool,
    /// Store in BM25 index
    #[serde(default = "default_true")]
    pub store_bm25: bool,
    /// Generate file summaries during indexing.
    ///
    /// Summaries feed NL document export only; no summary vectors, BM25
    /// documents, or metadata rows are written anymore.
    #[serde(default = "default_true")]
    pub store_summaries: bool,
    /// Build relation index during full indexing.
    ///
    /// This flag controls whether the relation index is built during
    /// full (non-incremental) indexing. It works in conjunction with:
    /// - `HotUpdateConfig.build_relations`: Hot-update switch for relations
    /// - `RelationConfig.index.enabled`: Feature-level switch for relations
    ///
    /// The effective flag for full indexing is: `indexer.build_relations && relation.index.enabled`
    /// The effective flag for hot updates is: `relation.index.enabled && indexer.build_relations && hot_update.build_relations`
    ///
    /// This allows independent control over full-index vs hot-update relation
    /// building. For example, you can disable relation updates during hot-reload
    /// while still building relations during full index.
    #[serde(default = "default_true")]
    pub build_relations: bool,
    /// Auto-retry Embedding dead letters with token-budget truncation.
    ///
    /// Deterministic over-length failures (embedder 400) fail identically on
    /// every retry; enabling this lets the periodic sweep and the manual
    /// trigger re-chunk the file, truncate over-budget chunks and re-embed
    /// them once. Manual API/CLI invocation ignores this switch; a module is
    /// only ever retried once (`truncated` marker in the index state).
    #[serde(default)]
    pub dead_letter_truncate_retry: bool,
    /// Embedder input token budget used as the truncation threshold
    /// (content tokens, excluding the provider template overhead).
    ///
    /// Chunks whose estimated token count exceeds this limit are truncated
    /// before (re-)embedding. Zero derives the threshold from the
    /// resolved embedder's single-item limit minus its template overhead,
    /// so a truncated chunk always passes local admission.
    #[serde(default = "default_embed_input_token_limit")]
    pub embed_input_token_limit: usize,
}

pub fn default_embed_input_token_limit() -> usize {
    0
}

fn default_extensions() -> Vec<String> {
    default_code_extensions()
}

/// File extensions indexed by default: the historical extension sets of the
/// long-standing default languages, plus every other AST-parsable code
/// language from the language registry.
///
/// Markup, style and template languages (Html, Css, Scss, Less, Vue, Svelte,
/// Ejs) stay opt-in so default runs do not sweep view and template assets
/// into the code index. Previously-default languages keep their exact
/// historical sets so existing indexes do not churn; every other registry
/// language contributes its full extension set, so newly added languages
/// enter the default range without touching this list.
fn default_code_extensions() -> Vec<String> {
    use cce_types::language::Language;
    use std::collections::HashSet;

    let mut extensions = vec![
        "rs".to_string(),
        "py".to_string(),
        "js".to_string(),
        "ts".to_string(),
        "c".to_string(),
        "cpp".to_string(),
        "java".to_string(),
        "go".to_string(),
    ];
    let mut seen: HashSet<String> = extensions.iter().cloned().collect();
    let historical: HashSet<Language> = [
        Language::Rust,
        Language::Python,
        Language::JavaScript,
        Language::TypeScript,
        Language::C,
        Language::Cpp,
        Language::Java,
        Language::Go,
    ]
    .into_iter()
    .collect();
    let opt_out: HashSet<Language> = [
        Language::Html,
        Language::Css,
        Language::Scss,
        Language::Less,
        Language::Vue,
        Language::Svelte,
        Language::Ejs,
    ]
    .into_iter()
    .collect();
    for language in Language::ast_parsable_languages() {
        if historical.contains(language) || opt_out.contains(language) {
            continue;
        }
        for ext in language.common_extensions() {
            if seen.insert((*ext).to_string()) {
                extensions.push((*ext).to_string());
            }
        }
    }
    extensions
}

fn default_exclude_dirs() -> Vec<String> {
    vec![
        "node_modules".to_string(),
        "target".to_string(),
        ".git".to_string(),
        "vendor".to_string(),
        "dist".to_string(),
        "build".to_string(),
    ]
}

impl Default for IndexerConfig {
    fn default() -> Self {
        Self {
            extensions: default_extensions(),
            exclude_dirs: vec![
                "node_modules".to_string(),
                "target".to_string(),
                ".git".to_string(),
                "vendor".to_string(),
                "dist".to_string(),
                "build".to_string(),
            ],
            // Storage flags default to enabled, matching the field-level
            // serde defaults and the documented configuration defaults:
            // "no configuration file" must index vectors and BM25 rather
            // than silently storing nothing.
            store_vectors: true,
            store_bm25: true,
            store_summaries: true,
            build_relations: true,
            dead_letter_truncate_retry: false,
            embed_input_token_limit: default_embed_input_token_limit(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_orchestrator_config() {
        let config = OrchestratorConfig::default();
        assert_eq!(config.batch.scan_batch_size, 100);
        assert_eq!(config.batch.parse_concurrency, 10);
        assert_eq!(config.batch.embedding_microbatch_concurrency, 4);
        assert_eq!(
            BatchConfig::low_memory().embedding_microbatch_concurrency,
            1
        );
        assert!(config.hot_update.enabled);
        assert!(config.cache.enabled);
    }

    #[test]
    fn test_batch_config_presets() {
        let small = BatchConfig::small_project();
        assert!(small.scan_batch_size < 100);

        let large = BatchConfig::large_project();
        assert!(large.scan_batch_size > 100);

        let low_mem = BatchConfig::low_memory();
        assert!(low_mem.parse_concurrency < 5);
    }

    #[test]
    fn test_default_hot_update_config() {
        let config = HotUpdateConfig::default();
        assert!(config.enabled);
        assert!(config.build_relations);
        assert_eq!(config.batch_size, 10);
    }

    #[test]
    fn test_default_debounce_config() {
        let config = DebounceConfig::default();
        assert_eq!(config.pending_interval_secs, 30);
        assert_eq!(config.max_wait_time_secs, 300);
    }

    #[test]
    fn test_default_cache_config() {
        let config = CacheConfig::default();
        assert_eq!(config.chunk_cache_size, 100);
        assert!(config.enabled);
    }

    #[test]
    fn test_default_indexer_config() {
        // Struct defaults must match the field-level serde defaults and the
        // documented configuration defaults: storage flags are on unless the
        // operator turns them off.
        let config = IndexerConfig::default();
        assert!(config.store_vectors);
        assert!(config.store_bm25);
        assert!(config.store_summaries);
        assert!(config.build_relations);
    }

    #[test]
    fn test_default_extensions_track_registry() {
        use cce_types::language::Language;
        use std::collections::HashSet;
        let defaults: HashSet<String> = default_code_extensions().into_iter().collect();
        for language in Language::ast_parsable_languages() {
            let is_opt_out = matches!(
                language,
                Language::Html
                    | Language::Css
                    | Language::Scss
                    | Language::Less
                    | Language::Vue
                    | Language::Svelte
                    | Language::Ejs
            );
            if is_opt_out {
                for ext in language.common_extensions() {
                    assert!(
                        !defaults.contains(*ext),
                        "opt-out language {language:?} must stay out of defaults"
                    );
                }
                continue;
            }
            for ext in language.common_extensions() {
                let is_historical_variant =
                    matches!(
                        language,
                        Language::Rust
                            | Language::Python
                            | Language::JavaScript
                            | Language::TypeScript
                            | Language::C
                            | Language::Cpp
                            | Language::Java
                            | Language::Go
                    ) && !["rs", "py", "js", "ts", "c", "cpp", "java", "go"].contains(ext);
                if is_historical_variant {
                    continue;
                }
                assert!(
                    defaults.contains(*ext),
                    "registry language {language:?} extension {ext} must be in defaults"
                );
            }
        }
        assert!(defaults.contains("cs"));
    }
}
