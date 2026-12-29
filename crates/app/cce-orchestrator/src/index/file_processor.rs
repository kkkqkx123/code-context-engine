//! File processing logic
//!
//! This module handles processing of different file types,
//! including source code, documentation, and plain text files.
//!
//! # Caching
//!
//! FileProcessor uses an LRU cache to avoid reprocessing the same file content.
//! The cache size is configurable and defaults to 100 entries.

mod builder;
mod code;
mod document;

use cce_config::{AstToNlConfig, ChunkingConfig, LicenseHeaderConfig};
use cce_metrics::{CallsPruneMetrics, FileProcessingMetrics, ParserMetrics, PipelineStageMetrics};
use cce_parser::ast_to_nl::chunker::{ChunkedResult, GroupChunker};
use cce_parser::ast_to_nl::{AstToNlConverter, ConversionRequest};
use cce_parser::document::PipelineRouter;
use cce_parser::grouper::{PreprocessingPipeline, ProcessingResult};
use cce_parser::parser::ParseCoordinator;
use cce_plugin::PluginRegistry;
use cce_scanner::{
    FileContentPayload, FileEntry, RetainedBytes, read_verified_payload, read_verified_utf8,
    read_verified_utf8_for_entry_with_retained,
};
use cce_types::error::ParseError;
use cce_types::{ContentRoute, LanguageInfo, OutputMode, ParsedFile};

use super::super::error::OrchestratorError;

pub(crate) type ChunkCache = Arc<RwLock<ChunkCacheState>>;

use lru::LruCache;

/// Estimated resident bytes of one cached chunk set: owned text and
/// identifiers plus a per-chunk allowance for metadata and collections
/// that are not individually metered.
fn estimate_chunk_bytes(chunk: &ChunkedResult) -> usize {
    512 + chunk.text.len()
        + chunk.chunk_id.len()
        + chunk.source_group_id.len()
        + chunk.bm25_title.as_deref().map_or(0, str::len)
        + chunk
            .bm25_keywords
            .iter()
            .map(|keyword| keyword.len() + 24)
            .sum::<usize>()
}

fn estimate_chunked_bytes(chunks: &[ChunkedResult]) -> usize {
    chunks.iter().map(estimate_chunk_bytes).sum()
}

/// File chunk cache bounded by both entry count and estimated bytes.
///
/// The second tuple element of each entry is its accounted byte cost.
/// `max_entries == 0` disables the cache (no reads hit, writes dropped);
/// `max_bytes == 0` means no byte limit beyond the entry limit. A single
/// entry larger than the byte budget is never retained.
#[derive(Debug)]
pub(crate) struct ChunkCacheState {
    entries: LruCache<String, (Arc<[ChunkedResult]>, usize)>,
    bytes: usize,
    max_entries: usize,
    max_bytes: usize,
}

impl ChunkCacheState {
    pub(crate) fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            entries: LruCache::new(
                std::num::NonZeroUsize::new(max_entries.max(1))
                    .expect("entry cap is clamped to at least one"),
            ),
            bytes: 0,
            max_entries,
            max_bytes,
        }
    }

    /// Whether the cache retains nothing.
    pub(crate) fn is_enabled(&self) -> bool {
        self.max_entries > 0
    }

    pub(crate) fn peek(&self, key: &str) -> Option<&(Arc<[ChunkedResult]>, usize)> {
        if self.is_enabled() {
            self.entries.peek(key)
        } else {
            None
        }
    }

    pub(crate) fn put(&mut self, key: String, value: (Arc<[ChunkedResult]>, usize)) {
        if !self.is_enabled() {
            return;
        }
        let cost = estimate_chunked_bytes(&value.0);
        if self.max_bytes > 0 && cost > self.max_bytes {
            return;
        }
        if let Some((_, old_cost)) = self.entries.peek(&key) {
            self.bytes = self.bytes.saturating_sub(*old_cost);
        }
        while self.entries.len() >= self.max_entries
            || (self.max_bytes > 0 && self.bytes.saturating_add(cost) > self.max_bytes)
        {
            match self.entries.pop_lru() {
                Some((_, (_, evicted_cost))) => {
                    self.bytes = self.bytes.saturating_sub(evicted_cost);
                }
                None => break,
            }
        }
        self.bytes = self.bytes.saturating_add(cost);
        self.entries.put(key, (value.0, cost));
    }

    /// Accounted bytes held per retrieval path: (embedding, bm25).
    pub(crate) fn bytes_by_path(&self) -> (u64, u64) {
        let mut totals = (0u64, 0u64);
        for (_, (chunks, _)) in self.entries.iter() {
            for chunk in chunks.iter() {
                let bytes = estimate_chunk_bytes(chunk) as u64;
                match chunk.path {
                    cce_parser::ast_to_nl::chunker::ChunkPath::Embedding => {
                        totals.0 += bytes;
                    }
                    cce_parser::ast_to_nl::chunker::ChunkPath::Bm25 => {
                        totals.1 += bytes;
                    }
                }
            }
        }
        totals
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn cap(&self) -> usize {
        self.max_entries
    }

    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    pub(crate) fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }
}
use std::hash::{Hash, Hasher};

use std::sync::{Arc, Mutex};
use tokio::sync::RwLock;

/// Stable cache-key label for an output mode.
pub(crate) fn output_mode_label(mode: OutputMode) -> &'static str {
    match mode {
        OutputMode::Bm25 => "bm25",
        OutputMode::Embedding => "embedding",
        OutputMode::Both => "both",
    }
}

/// File processing result containing parsed file and chunked results
pub type FileProcessResult = (ParsedFile, Vec<ChunkedResult>);

/// Why a chunking-drift sweep left a file alone, or the chunks it rebuilt.
///
/// Both non-rebuild arms look identical to the regular change flow, yet they
/// mean opposite things to a sweep: [`Self::Drifted`] is the expected outcome
/// for a file edited outside change tracking, while [`Self::Unreadable`] means
/// the sweep could not reach the file at all (wrong project root, unmounted
/// path, permissions) and therefore did no work.
#[derive(Debug)]
pub enum RechunkOutcome {
    /// On-disk bytes still matched the recorded hash; these chunks reflect the
    /// current configuration.
    Rebuilt(Vec<ChunkedResult>),
    /// On-disk bytes no longer match the recorded hash; the regular change
    /// flow owns the file.
    Drifted,
    /// The file could not be read, so the sweep never inspected its content.
    Unreadable,
}

impl RechunkOutcome {
    /// Chunks of a rebuilt file, `None` for either skip reason.
    pub fn into_chunks(self) -> Option<Vec<ChunkedResult>> {
        match self {
            Self::Rebuilt(chunks) => Some(chunks),
            Self::Drifted | Self::Unreadable => None,
        }
    }

    /// Whether the sweep actually inspected the file's content.
    pub fn is_unreadable(&self) -> bool {
        matches!(self, Self::Unreadable)
    }
}

/// Complete file processing result including pre-processor output
///
/// This struct contains all processing artifacts for a single file,
/// enabling downstream consumers (like summary generation) to access
/// pre-processor results such as entity groups and merged call patterns.
#[derive(Debug, Clone)]
pub struct CompleteFileProcessResult {
    /// Parsed file. Document-route files carry a placeholder with no
    /// entities; code files carry the tree-sitter parse result.
    pub parsed_file: ParsedFile,
    /// Chunked results from AstToNl + Chunker
    pub chunks: Vec<ChunkedResult>,
    /// Pre-processor result with entity groups
    pub processing_result: Option<ProcessingResult>,
    /// Document summary (for document files)
    pub doc_summary: Option<cce_parser::document::DocSummary>,
    /// Blank segments the chunker had to drop while producing `chunks`.
    /// Non-zero means indexed content is incomplete: the file must be
    /// reported as degraded even though processing succeeded.
    pub dropped_blank_segments: usize,
    /// The domain terminology the pipeline placed into the indexed text.
    ///
    /// The counters describe how many expansions the file received, how
    /// many did not fit into the room their chunk reserved for them, and
    /// how many chunks broke their budget.
    pub vocabulary: cce_plugin::vocabulary::VocabularyStats,
    /// Bounded-template overflow counts aggregated over the file's
    /// conversions. Zero on document routes, which have no templates.
    pub template_truncations: cce_types::TemplateTruncationStats,
    /// Structured document pipeline degraded to plain text.
    pub document_degraded: bool,
    /// Tree-sitter reported syntax errors while parsing.
    /// Entities inside error regions may be missing, so the file counts
    /// as degraded even when entities and chunks are non-empty.
    pub has_syntax_errors: bool,
    /// Read-only ERROR / missing-token spans collected during parsing.
    /// Observational only: never used to change entities or degraded counts.
    pub syntax_diagnostics: Vec<cce_parser::parser::diagnostics::SyntaxDiagnostic>,
    /// Coarse triage tag for degraded parses (for aggregated reporting).
    pub syntax_diagnostic_tag: Option<String>,
}

/// Chunk cache statistics
#[derive(Debug, Clone)]
pub struct ChunkCacheStats {
    /// Current number of entries in cache
    pub entries: usize,
    /// Maximum entry capacity of cache (0 = disabled)
    pub capacity: usize,
    /// Accounted resident bytes of cached chunk sets
    pub bytes: usize,
    /// Maximum accounted bytes (0 = no byte limit)
    pub max_bytes: usize,
}

/// File processor for handling different file types
pub struct FileProcessor {
    /// Template coordinator: configuration mutations land here, and pool
    /// members are cloned from it when the pool is empty.
    pub(crate) coordinator: Arc<Mutex<ParseCoordinator>>,
    /// Idle coordinators available for checkout. Clones of this processor
    /// share the pool, so concurrent file tasks reuse built components
    /// instead of rebuilding them per file. Template mutations clear the
    /// pool so no member keeps stale configuration.
    pub(crate) coordinator_pool: Arc<Mutex<Vec<ParseCoordinator>>>,
    pub(crate) pre_processor: Arc<PreprocessingPipeline>,
    pub(crate) converter: Arc<AstToNlConverter>,
    pub(crate) chunker: Arc<GroupChunker>,
    /// Document processing pipeline for non-code files
    pub(crate) doc_pipeline: Arc<PipelineRouter>,
    /// LRU cache for chunk results to avoid duplicate processing
    ///
    /// Key: project_id + file_path + source_hash
    /// Value: chunked results + blank segments dropped during chunking
    pub(crate) chunk_cache: ChunkCache,
    /// Chunking configuration for document/text processing
    pub(crate) chunking_config: ChunkingConfig,
    /// Document-specific chunking configuration (if None, uses chunking_config)
    pub(crate) document_chunking_config: Option<ChunkingConfig>,
    /// The AST-to-NL configuration the converter and the chunker are built
    /// from.
    ///
    /// Injecting the plugin registry rebuilds both components; the stored
    /// configuration keeps them on the project's own settings instead of
    /// falling back to the defaults.
    pub(crate) ast_to_nl_config: AstToNlConfig,
    /// Hash of the AST-to-NL configuration. `pipeline_fingerprint()` folds
    /// this together with the parser pipeline version and the TextGen plugin
    /// set fingerprint to drive storage-module drift detection.
    pub(crate) pipeline_fingerprint: String,
    /// Plugin registry for NL template generation
    pub(crate) plugin_registry: Option<Arc<PluginRegistry>>,
    /// Parser metrics collector
    pub(crate) parser_metrics: Option<Arc<ParserMetrics>>,
    /// Pipeline stage metrics for grouper
    pub(crate) grouper_metrics: Option<Arc<PipelineStageMetrics>>,
    /// Pipeline stage metrics for converter
    pub(crate) converter_metrics: Option<Arc<PipelineStageMetrics>>,
    /// Pipeline stage metrics for chunker
    pub(crate) chunker_metrics: Option<Arc<PipelineStageMetrics>>,
    /// `calls:` prune counters for the converter stage
    pub(crate) calls_prune_metrics: Option<Arc<CallsPruneMetrics>>,
    /// File-level end-to-end processing metrics
    pub(crate) file_processing_metrics: Option<Arc<FileProcessingMetrics>>,
    /// Project ID for cache key isolation
    pub(crate) project_id: i64,
    /// License header filtering configuration applied to the parser
    pub(crate) license_header: LicenseHeaderConfig,
}

impl Default for FileProcessor {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for FileProcessor {
    fn clone(&self) -> Self {
        Self {
            coordinator: Arc::clone(&self.coordinator),
            coordinator_pool: Arc::clone(&self.coordinator_pool),
            pre_processor: Arc::clone(&self.pre_processor),
            converter: Arc::clone(&self.converter),
            chunker: Arc::clone(&self.chunker),
            doc_pipeline: Arc::clone(&self.doc_pipeline),
            chunk_cache: Arc::clone(&self.chunk_cache),
            chunking_config: self.chunking_config.clone(),
            document_chunking_config: self.document_chunking_config.clone(),
            ast_to_nl_config: self.ast_to_nl_config.clone(),
            pipeline_fingerprint: self.pipeline_fingerprint.clone(),
            plugin_registry: self.plugin_registry.clone(),
            parser_metrics: self.parser_metrics.clone(),
            grouper_metrics: self.grouper_metrics.clone(),
            converter_metrics: self.converter_metrics.clone(),
            chunker_metrics: self.chunker_metrics.clone(),
            calls_prune_metrics: self.calls_prune_metrics.clone(),
            file_processing_metrics: self.file_processing_metrics.clone(),
            project_id: self.project_id,
            license_header: self.license_header.clone(),
        }
    }
}

impl FileProcessor {
    /// Default cache size (entries)
    pub(crate) const DEFAULT_CACHE_SIZE: usize = 100;

    /// Default chunk cache byte budget (accounted estimated bytes)
    pub(crate) const DEFAULT_CACHE_BYTES: usize = 32 * 1024 * 1024;

    /// Run `parse` with a pooled coordinator, returning it to the pool.
    ///
    /// Checkout pops an idle coordinator or clones the template when the
    /// pool is empty (bounded by the number of concurrent parses), so
    /// the common path never rebuilds parser components. A poisoned lock
    /// recovers its guard instead of failing the parse.
    pub(crate) fn with_coordinator<R>(&self, parse: impl FnOnce(&mut ParseCoordinator) -> R) -> R {
        let pooled = self
            .coordinator_pool
            .lock()
            .unwrap_or_else(|poison| {
                tracing::warn!("Coordinator pool mutex was poisoned; recovering guard");
                poison.into_inner()
            })
            .pop();
        let mut coordinator = match pooled {
            Some(coordinator) => coordinator,
            None => self
                .coordinator
                .lock()
                .unwrap_or_else(|poison| {
                    tracing::warn!("Parser coordinator mutex was poisoned; recovering guard");
                    poison.into_inner()
                })
                .clone(),
        };
        let result = parse(&mut coordinator);
        self.coordinator_pool
            .lock()
            .unwrap_or_else(|poison| {
                tracing::warn!("Coordinator pool mutex was poisoned; recovering guard");
                poison.into_inner()
            })
            .push(coordinator);
        result
    }

    /// Drop every pooled coordinator.
    ///
    /// Called after the template coordinator's configuration changes so
    /// the next checkout clones a member carrying the new configuration.
    pub(crate) fn clear_coordinator_pool(&self) {
        self.coordinator_pool
            .lock()
            .unwrap_or_else(|poison| {
                tracing::warn!("Coordinator pool mutex was poisoned; recovering guard");
                poison.into_inner()
            })
            .clear();
    }

    /// Get a reference to the AST-to-NL converter
    pub fn converter(&self) -> &AstToNlConverter {
        &self.converter
    }

    /// Deterministic fingerprint of the chunking configuration that produced
    /// this processor's chunks. Hot-update storage modules fold it into their
    /// per-file progress markers so a chunking-config change between a crash
    /// and its resume invalidates previously-completed work.
    pub fn chunking_fingerprint(&self) -> String {
        self.chunking_config.fingerprint()
    }

    /// Fingerprint of the full AST-to-NL pipeline configuration.
    ///
    /// Drives storage-module drift detection (`chunking_fingerprint_*` in
    /// `project_meta`); any converter or chunking change produces a new
    /// fingerprint and triggers a regeneration sweep.
    pub fn pipeline_fingerprint(&self) -> String {
        let mut material = String::with_capacity(192);
        material.push_str(&self.pipeline_fingerprint);
        material.push('|');
        material.push_str(cce_parser::ast_to_nl::PIPELINE_VERSION);
        // Token pricing is output-shaping: a tokenizer or coefficient
        // change must drift-rebuild exactly like a converter change.
        material.push('|');
        material.push_str(&cce_utils::token_estimation::estimator_fingerprint(
            self.chunking_config.token_estimator(),
        ));
        material.push('|');
        material.push_str(&self.chunking_config.template_overhead_tokens().to_string());
        if let Some(registry) = &self.plugin_registry {
            material.push('|');
            material.push_str(&registry.textgen_fingerprint());
            material.push('|');
            material.push_str(&registry.vocabulary_fingerprint());
        }
        cce_utils::hash::calculate_hash(material.as_bytes())
    }

    /// Convert grouped entities to natural language.
    ///
    /// Converter metrics only record actual conversion work.
    pub(crate) fn convert_groups(
        &self,
        groups: &[cce_types::grouper::EntityGroup],
        file_path: &str,
        processing_result: &ProcessingResult,
        source: &str,
        request: Option<&ConversionRequest>,
    ) -> Vec<cce_types::ast_to_nl::GroupConversions> {
        let converter_start = std::time::Instant::now();
        let output = self.converter.convert_entity_groups(
            groups,
            file_path,
            request,
            Some(processing_result),
            Some(source),
        );
        let converter_latency = converter_start.elapsed().as_secs_f64() * 1000.0;
        if let Some(ref metrics) = self.converter_metrics {
            metrics.record(
                processing_result.stats.output_groups,
                output.groups.len(),
                converter_latency,
                false,
            );
        }
        if output.dedup_skipped_entities > 0 {
            tracing::debug!(
                file_path,
                dedup_skipped = output.dedup_skipped_entities,
                "Entity conversions dropped as duplicate coverage"
            );
        }
        if let Some(ref metrics) = self.calls_prune_metrics {
            let stats = &output.prune_stats;
            metrics.record(
                stats.callees_total as u64,
                stats.callees_pruned as u64,
                stats.lines_removed as u64,
                stats.lines_guard_retained as u64,
            );
        }
        output.groups
    }

    /// Re-chunk one file from its on-disk content for chunking-drift sweeps.
    ///
    /// Reads the file and verifies its raw bytes still hash to
    /// `expected_hash`; a mismatch (or an unreadable file) means the file
    /// drifted outside change tracking, so `Ok(None)` is returned and the
    /// regular change flow stays responsible for it. On a match the full
    /// local pipeline runs under the CURRENT configuration, so the sweep
    /// output always reflects the latest pipeline behavior: code files go
    /// through parse → group → convert → chunk, while document/config/text
    /// files are re-chunked through the document pipeline under `output_mode`.
    ///
    /// Callers that must tell drift apart from an unreadable path use
    /// [`Self::rechunk_file_from_disk_with_outcome`] instead.
    pub async fn rechunk_file_from_disk(
        &mut self,
        read_path: &std::path::Path,
        relative_path: &str,
        expected_hash: &str,
        output_mode: OutputMode,
    ) -> Result<Option<Vec<ChunkedResult>>, OrchestratorError> {
        Ok(self
            .rechunk_file_from_disk_with_outcome(
                read_path,
                relative_path,
                expected_hash,
                output_mode,
            )
            .await?
            .into_chunks())
    }

    /// Same as [`Self::rechunk_file_from_disk`], but reports why a file was
    /// left alone.
    ///
    /// Drift and an unreadable path look identical to the regular change flow
    /// yet mean opposite things to a sweep: drift is expected and correct to
    /// leave alone, while an unreadable path means the sweep itself is broken
    /// (wrong project root, missing mount, permissions) and must not be
    /// recorded as finished.
    pub async fn rechunk_file_from_disk_with_outcome(
        &mut self,
        read_path: &std::path::Path,
        relative_path: &str,
        expected_hash: &str,
        output_mode: OutputMode,
    ) -> Result<RechunkOutcome, OrchestratorError> {
        // Verified read through the scanner: drifted bytes mean the file moved
        // outside change tracking, so the sweep leaves it to the regular change
        // flow. Decoding failures still surface as errors.
        let content = match read_verified_utf8(read_path, Some(expected_hash)).await {
            Ok(content) => content,
            Err(ParseError::ContentChanged(reason)) => {
                tracing::warn!(
                    path = %read_path.display(),
                    %reason,
                    "Chunking-drift sweep found drifted on-disk content; skipping"
                );
                return Ok(RechunkOutcome::Drifted);
            }
            Err(ParseError::Io(error)) => {
                tracing::warn!(
                    path = %read_path.display(),
                    %error,
                    "Chunking-drift sweep cannot read file; skipping"
                );
                return Ok(RechunkOutcome::Unreadable);
            }
            Err(error) => return Err(OrchestratorError::Parse(error)),
        };

        // Route like `process_file`: code files run the AST pipeline, while
        // document/config/text files belong to the document pipeline.
        let language_info = LanguageInfo::detect_from_path(relative_path);
        let route = ContentRoute::from_language_info(&language_info);
        if route.is_document() {
            // Use document-specific chunking config if available, otherwise default
            let chunking_config = self
                .document_chunking_config
                .as_ref()
                .unwrap_or(&self.chunking_config);
            let (chunks, _, _, _) =
                self.process_doc(&content, relative_path, output_mode, chunking_config)?;
            Ok(RechunkOutcome::Rebuilt(chunks))
        } else {
            let parsed = self.with_coordinator(|coordinator| {
                coordinator.parse_with_language_info(relative_path, &content, &language_info)
            })?;
            let output = self
                .process_parsed_file_with_mode(&parsed, Some(output_mode))
                .await?;
            Ok(RechunkOutcome::Rebuilt(output.chunks))
        }
    }

    /// Re-chunk one file from a content payload for chunking-drift sweeps.
    ///
    /// Semantics mirror [`Self::rechunk_file_from_disk`]: drifted or
    /// unsupplied content yields `Ok(None)` and stays with the regular change
    /// flow, while decoding failures surface as errors.
    pub async fn rechunk_payload(
        &mut self,
        payload: &FileContentPayload,
        local_path: Option<&std::path::Path>,
        output_mode: OutputMode,
    ) -> Result<Option<Vec<ChunkedResult>>, OrchestratorError> {
        let relative_path = payload.relative_path.to_string_lossy().to_string();
        let content = match read_verified_payload(payload, local_path).await {
            Ok(content) => content,
            Err(ParseError::ContentChanged(reason)) => {
                tracing::warn!(
                    path = %relative_path,
                    %reason,
                    "Chunking-drift sweep found drifted content; skipping"
                );
                return Ok(None);
            }
            Err(ParseError::Io(error)) => {
                tracing::warn!(
                    path = %relative_path,
                    %error,
                    "Chunking-drift sweep cannot load content; skipping"
                );
                return Ok(None);
            }
            Err(error) => return Err(OrchestratorError::Parse(error)),
        };

        let language_info = LanguageInfo::detect_from_path(&relative_path);
        let route = ContentRoute::from_language_info(&language_info);
        if route.is_document() {
            let chunking_config = self
                .document_chunking_config
                .as_ref()
                .unwrap_or(&self.chunking_config);
            let (chunks, _, _, _) =
                self.process_doc(&content, &relative_path, output_mode, chunking_config)?;
            Ok(Some(chunks))
        } else {
            let parsed = self.with_coordinator(|coordinator| {
                coordinator.parse_with_language_info(&relative_path, &content, &language_info)
            })?;
            let output = self
                .process_parsed_file_with_mode(&parsed, Some(output_mode))
                .await?;
            Ok(Some(output.chunks))
        }
    }

    /// Process a file based on its type
    pub async fn process_file(
        &mut self,
        file_entry: &FileEntry,
    ) -> Result<FileProcessResult, OrchestratorError> {
        // This entry has no output-mode context, so document files keep the
        // full generation (Both) as a safe fallback.
        let (content, route) = Self::read_and_route(file_entry).await?;
        if route.is_document() {
            self.process_document_file(file_entry, &content, OutputMode::Both)
                .await
        } else {
            self.process_code_file(file_entry, &content).await
        }
    }

    /// Read a file's verified content and resolve its processing route.
    ///
    /// Every entry point shares this single read-and-route step so the
    /// document/code decision is not re-derived at each call site.
    pub(crate) async fn read_and_route(
        file_entry: &FileEntry,
    ) -> Result<(String, ContentRoute), OrchestratorError> {
        Self::read_and_route_with_retained(file_entry, None).await
    }

    /// [`Self::read_and_route`] honoring scan-retained bytes: when the
    /// scanner kept the hashed bytes and the entry fingerprint still
    /// matches the file, processing consumes them without a re-read.
    pub(crate) async fn read_and_route_with_retained(
        file_entry: &FileEntry,
        retained: Option<&RetainedBytes>,
    ) -> Result<(String, ContentRoute), OrchestratorError> {
        // Reuse the scan-phase fingerprint when the file is unchanged
        // (encoding detection happens after the check).
        let content = read_verified_utf8_for_entry_with_retained(file_entry, retained)
            .await
            .map_err(OrchestratorError::Parse)?;
        let language_info = file_entry.language_info.as_ref().ok_or_else(|| {
            OrchestratorError::Parse(ParseError::unsupported_language(format!(
                "no language info for file: {}",
                file_entry.path.display()
            )))
        })?;
        Ok((content, ContentRoute::from_language_info(language_info)))
    }

    /// Read a content payload and resolve its processing route.
    ///
    /// Ready payloads never touch the filesystem; on-demand payloads load
    /// from `local_path` exactly like the historical path-based read. The
    /// route derives from the canonical relative identity, never from a
    /// local absolute path.
    pub(crate) async fn read_and_route_payload(
        payload: &FileContentPayload,
        local_path: Option<&std::path::Path>,
    ) -> Result<(String, ContentRoute), OrchestratorError> {
        let content = read_verified_payload(payload, local_path)
            .await
            .map_err(OrchestratorError::Parse)?;
        let language_info =
            LanguageInfo::detect_from_path(&payload.relative_path.to_string_lossy());
        Ok((content, ContentRoute::from_language_info(&language_info)))
    }

    /// Build the transient manifest entry backing payload processing.
    ///
    /// Identity, language and hash come from the payload; size and
    /// modification time fall back to deterministic values when the supplier
    /// did not state them, so remote payloads without stat stay stable.
    pub(crate) fn entry_from_payload(
        payload: &FileContentPayload,
        content: &str,
        local_path: Option<&std::path::Path>,
    ) -> FileEntry {
        let relative = payload.relative_path.to_string_lossy().to_string();
        let language_info = LanguageInfo::detect_from_path(&relative);
        let content_hash = payload
            .expected_hash
            .clone()
            .unwrap_or_else(|| cce_utils::hash::calculate_hash(content.as_bytes()));
        let size = payload.size.unwrap_or(content.len() as u64);
        let modified = payload
            .modified
            .unwrap_or_else(|| std::time::UNIX_EPOCH.into());
        let path = local_path.map_or_else(
            || payload.relative_path.clone(),
            |local| local.to_path_buf(),
        );
        FileEntry {
            path,
            relative_path: payload.relative_path.clone(),
            size,
            modified,
            content_hash: Some(content_hash),
            language_info: Some(language_info),
        }
    }

    /// Process a file and return complete result including pre-processor output
    ///
    /// This method provides access to `ProcessingResult` which contains
    /// entity groups, merged call patterns, and utility function markings.
    /// Useful for summary generation and other downstream tasks that need
    /// pre-processor insights.
    pub async fn process_file_complete(
        &mut self,
        file_entry: &FileEntry,
        output_mode: OutputMode,
    ) -> Result<CompleteFileProcessResult, OrchestratorError> {
        let (content, route) = Self::read_and_route(file_entry).await?;
        if route.is_document() {
            self.process_document_file_complete(file_entry, &content, output_mode)
                .await
        } else {
            self.process_code_file_complete(file_entry, &content, output_mode)
                .await
        }
    }

    /// Fresh-file pipeline with the CPU stage offloaded to the blocking pool.
    ///
    /// Async file IO stays on the workers; parse, grouping, conversion and
    /// chunking run under `spawn_blocking` so CPU-bound files cannot starve
    /// the workers serving progress reporting, checkpoints and storage IO.
    /// Takes ownership so the CPU stage can move into the blocking closure;
    /// callers that reuse a processor must clone first, as the batch loop
    /// already does per file. The returned flag mirrors the batch loop's
    /// lossy-decode check.
    pub async fn process_entry_blocking(
        self,
        file_entry: FileEntry,
        output_mode: OutputMode,
    ) -> Result<(CompleteFileProcessResult, bool), OrchestratorError> {
        self.process_entry_blocking_with_retained(file_entry, output_mode, None)
            .await
    }

    /// [`Self::process_entry_blocking`] consuming scan-retained bytes
    /// when the retained cache still matches the entry fingerprint.
    pub async fn process_entry_blocking_with_retained(
        mut self,
        file_entry: FileEntry,
        output_mode: OutputMode,
        retained: Option<std::sync::Arc<RetainedBytes>>,
    ) -> Result<(CompleteFileProcessResult, bool), OrchestratorError> {
        let (content, route) =
            Self::read_and_route_with_retained(&file_entry, retained.as_deref()).await?;
        let content_lossy = content.contains('\u{FFFD}');
        let blocking = if route.is_document() {
            tokio::task::spawn_blocking(move || {
                self.process_document_file_complete_sync(&file_entry, &content, output_mode)
            })
            .await
        } else {
            tokio::task::spawn_blocking(move || {
                self.process_code_file_with_mode_sync(&file_entry, &content, output_mode)
            })
            .await
        };
        let complete = blocking
            .map_err(|join| OrchestratorError::index("file_task_join", join.to_string()))??;
        Ok((complete, content_lossy))
    }

    /// Build the chunk cache key for a file (project, path, mode, source hash).
    ///
    /// `mode_label` is part of the key: entries generated under different
    /// output modes contain different chunk sets and must never be served to
    /// a caller requesting another mode. The AST path passes a fixed label
    /// because its chunk generation has no mode dimension.
    pub(crate) fn chunk_cache_key(&self, path: &str, source: &str, mode_label: &str) -> String {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        source.hash(&mut hasher);
        let source_hash = hasher.finish();
        format!(
            "{}:{}:{}:{}:{}",
            self.project_id,
            path,
            mode_label,
            source_hash,
            self.pipeline_fingerprint()
        )
    }

    /// Clear the chunk cache
    ///
    /// This can be called to free memory or force re-computation.
    pub async fn clear_cache(&mut self) {
        {
            let mut cache = self.chunk_cache.write().await;
            cache.clear();
        }
        tracing::debug!("Chunk cache cleared");
    }

    /// Accounted cache bytes per retrieval path: (embedding, bm25).
    pub async fn chunk_cache_bytes_by_path(&self) -> (u64, u64) {
        self.chunk_cache.read().await.bytes_by_path()
    }

    /// Get chunk cache statistics
    pub async fn cache_stats(&self) -> ChunkCacheStats {
        let cache = self.chunk_cache.read().await;
        ChunkCacheStats {
            entries: cache.len(),
            capacity: cache.cap(),
            bytes: cache.bytes(),
            max_bytes: cache.max_bytes(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimator_change_invalidates_chunking_fingerprint_and_cache_key() {
        let sparse = FileProcessor::new()
            .with_project_id(7)
            .with_token_estimator(
                Arc::new(cce_utils::token_estimation::TokenEstimator::new(1.0, 0.25)),
                0,
            );
        let dense = FileProcessor::new()
            .with_project_id(7)
            .with_token_estimator(
                Arc::new(cce_utils::token_estimation::TokenEstimator::new(1.0, 1.0)),
                0,
            );
        assert_ne!(sparse.chunking_fingerprint(), dense.chunking_fingerprint());
        assert_ne!(
            sparse.chunk_cache_key("src/main.rs", "fn main() {}", "both"),
            dense.chunk_cache_key("src/main.rs", "fn main() {}", "both")
        );
    }

    /// The sweep fallback must only serve files whose on-disk bytes still
    /// hash to the recorded content hash.
    #[tokio::test]
    async fn rechunk_from_disk_verifies_content_hash() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let path = dir.path().join("sample.rs");
        let source = "pub fn alpha() -> i32 { 1 }\n";
        std::fs::write(&path, source).expect("write file");
        let stale_hash = cce_utils::hash::calculate_hash(b"outdated bytes");

        let mut processor = FileProcessor::new();

        let skipped = processor
            .rechunk_file_from_disk(&path, "src/sample.rs", &stale_hash, OutputMode::Both)
            .await
            .expect("rechunk probe");
        assert!(
            skipped.is_none(),
            "a drifted file must be left to the regular change flow"
        );

        let fresh_hash = cce_utils::hash::calculate_hash(source.as_bytes());
        let chunks = processor
            .rechunk_file_from_disk(&path, "src/sample.rs", &fresh_hash, OutputMode::Both)
            .await
            .expect("rechunk probe")
            .expect("matching content must produce chunks");
        assert!(!chunks.is_empty());
    }

    /// A drifted file and an unreachable path must be distinguishable: drift is
    /// a normal skip, an unreadable path means the sweep did no work.
    #[tokio::test]
    async fn rechunk_outcome_separates_drift_from_unreadable_paths() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let path = dir.path().join("sample.rs");
        let source = "pub fn alpha() -> i32 { 1 }\n";
        std::fs::write(&path, source).expect("write file");
        let stale_hash = cce_utils::hash::calculate_hash(b"outdated bytes");

        let mut processor = FileProcessor::new();
        let drifted = processor
            .rechunk_file_from_disk_with_outcome(
                &path,
                "src/sample.rs",
                &stale_hash,
                OutputMode::Both,
            )
            .await
            .expect("rechunk probe");
        assert!(
            matches!(drifted, RechunkOutcome::Drifted),
            "changed bytes are drift, not a broken sweep"
        );
        assert!(!drifted.is_unreadable());
        assert!(drifted.into_chunks().is_none());

        // A path that does not exist is what a wrongly resolved project root
        // produces: the sweep must report it as unreadable, not as drift.
        let missing = dir.path().join("does-not-exist.rs");
        let unreadable = processor
            .rechunk_file_from_disk_with_outcome(
                &missing,
                "src/does-not-exist.rs",
                &stale_hash,
                OutputMode::Both,
            )
            .await
            .expect("rechunk probe");
        assert!(
            unreadable.is_unreadable(),
            "a missing file must not be reported as drift"
        );
        assert!(unreadable.into_chunks().is_none());

        // The plain entry point keeps its historical shape for callers that
        // only care about chunks.
        let plain = processor
            .rechunk_file_from_disk(&path, "src/sample.rs", &stale_hash, OutputMode::Both)
            .await
            .expect("rechunk probe");
        assert!(plain.is_none());
    }

    /// Non-code files are swept through the document pipeline.
    #[tokio::test]
    async fn rechunk_from_disk_sweeps_document_files() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let path = dir.path().join("README.md");
        std::fs::write(&path, "# guide\n\nSome explanatory text.\n").expect("write file");
        let hash =
            cce_utils::hash::calculate_hash("# guide\n\nSome explanatory text.\n".as_bytes());

        let mut processor = FileProcessor::new();
        let chunks = processor
            .rechunk_file_from_disk(&path, "README.md", &hash, OutputMode::Both)
            .await
            .expect("rechunk probe")
            .expect("document files must be re-chunked by the sweep");
        assert!(!chunks.is_empty());
        assert!(
            chunks
                .iter()
                .all(|chunk| chunk.metadata.content_type.is_document()),
            "swept document chunks must be document-typed"
        );
    }

    /// The shared read-and-route step reads the verified content once and
    /// resolves the document/code pipeline from the entry's language info.
    #[tokio::test]
    async fn read_and_route_reads_content_and_classifies_route() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let cases = [
            ("README.md", "# guide\n", true),
            ("main.rs", "fn main() {}\n", false),
        ];
        for (name, source, is_document) in cases {
            let path = dir.path().join(name);
            std::fs::write(&path, source).expect("write file");
            let metadata = std::fs::metadata(&path).expect("stat file");
            let entry = FileEntry {
                path: path.clone(),
                relative_path: std::path::PathBuf::from(name),
                size: metadata.len(),
                modified: metadata.modified().expect("mtime").into(),
                content_hash: Some(cce_utils::hash::calculate_hash(source.as_bytes())),
                language_info: Some(LanguageInfo::detect_from_path(name)),
            };

            let (content, route) = FileProcessor::read_and_route(&entry)
                .await
                .expect("read-and-route");
            assert_eq!(content, source);
            assert_eq!(route.is_document(), is_document, "route for {name}");
        }
    }

    /// `with_chunk_cache_size` must set the LRU capacity so that the
    /// cache_stats method reports the correct maximum.
    #[tokio::test]
    async fn with_chunk_cache_size_sets_capacity() {
        let processor = FileProcessor::new().with_chunk_cache_size(42);
        let stats = processor.cache_stats().await;
        assert_eq!(stats.capacity, 42);
        assert_eq!(stats.entries, 0);
    }

    /// Clones share one coordinator pool: a checkout on the clone reuses
    /// the member the original returned instead of building new
    /// components, and clearing drains the pool for the next checkout.
    #[test]
    fn coordinator_pool_reuses_members_across_clones() {
        let processor = FileProcessor::new();
        let clone = processor.clone();
        assert!(Arc::ptr_eq(
            &processor.coordinator_pool,
            &clone.coordinator_pool
        ));

        processor.with_coordinator(|_| {});
        assert_eq!(
            processor.coordinator_pool.lock().expect("pool lock").len(),
            1,
            "the checked-out coordinator returns to the pool"
        );

        clone.with_coordinator(|_| {});
        assert_eq!(
            processor.coordinator_pool.lock().expect("pool lock").len(),
            1,
            "the clone reuses the pooled member instead of growing the pool"
        );

        clone.clear_coordinator_pool();
        assert_eq!(
            processor.coordinator_pool.lock().expect("pool lock").len(),
            0
        );
    }
}
