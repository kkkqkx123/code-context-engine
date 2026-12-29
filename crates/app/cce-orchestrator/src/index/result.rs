//! Indexing result types
//!
//! This module provides a summary of indexing operations for reporting purposes.

use cce_storage_common::{FulltextWriteMetrics, VectorWriteMetrics};

/// Execution outcome for a full index operation.
///
/// Replaces the implicit "errors list means partial failure" convention
/// with an explicit enum that callers must match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IndexExecutionOutcome {
    /// All required stages completed successfully.
    Success,
    /// One or more required stages failed; the result is partial.
    /// Contains non-blocking warnings only.
    Incomplete { errors: Vec<String> },
}

/// Cumulative vector-stage work recorded inside the storage coordinator.
///
/// Durations are converted to milliseconds when folded into
/// [`IndexStageTimings`]; the counters stay in nanoseconds until that point.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct VectorStageMetrics {
    pub embed_nanos: u64,
    pub point_build_nanos: u64,
    pub metadata_nanos: u64,
    pub work_unit_nanos: u64,
    pub flush_nanos: u64,
    pub stage_push_nanos: u64,
    pub entity_lookup_nanos: u64,
    pub delay_nanos: u64,
    pub work_unit_query_nanos: u64,
    pub work_unit_queries: u64,
    pub microbatches: u64,
    pub chunk_rows: u64,
    pub entity_mappings: u64,
    pub staged_records_max: u64,
}

/// Wall-clock accounting for one full-index run.
///
/// Per-batch stages accumulate across the run. `batch_overhead_ms` is the
/// remainder of the batch loop after all explicitly timed stages, covering
/// state tracking, checkpoints, and bookkeeping.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexStageTimings {
    pub scan_ms: u64,
    pub batch_process_ms: u64,
    pub batch_setup_ms: u64,
    pub entity_store_ms: u64,
    pub vector_store_ms: u64,
    pub bm25_store_ms: u64,
    pub summary_ms: u64,
    pub relation_ms: u64,
    /// File replay loop of symbol registration only. The closing rebuilds
    /// it used to include are timed separately below: replay plus the
    /// export, type-index and overload rebuilds reconstructs the old
    /// combined total. (Flat time is inside replay for disk-backed builds,
    /// which drain per file; it is a closing step only for in-memory builds.)
    pub relation_symbol_register_ms: u64,
    pub symbol_propagation_ms: u64,
    pub relation_register_ms: u64,
    pub relation_resolve_ms: u64,
    /// Type-context installation per file inside the resolve pass
    /// (rebuilding one file's scoped bindings while it is processed).
    /// Together with the three fields below this sums to
    /// `relation_resolve_ms`; the split exists so a future optimization
    /// can aim at the dominating sub-phase instead of the whole block.
    pub relation_resolve_infer_ms: u64,
    /// Per-file local symbol table construction inside the resolve pass.
    pub relation_resolve_local_ms: u64,
    /// Relation matching per file (resolver plus plugin injection).
    pub relation_resolve_match_ms: u64,
    /// Per-file teardown inside the resolve pass
    /// (clearing the local table and forgetting the type context).
    pub relation_resolve_cleanup_ms: u64,
    pub relation_artifact_ms: u64,
    pub relation_publish_ms: u64,
    pub relation_publish_store_ms: u64,
    /// Artifact row validation inside publish.
    pub relation_publish_validate_ms: u64,
    /// Artifact write-to-metadata-store inside publish.
    pub relation_publish_write_ms: u64,
    /// Manifest activation inside publish.
    pub relation_publish_activate_ms: u64,
    /// Snapshot load-from-store plus runtime swap inside publish.
    pub relation_publish_load_ms: u64,
    pub relation_state_mark_ms: u64,
    pub finalize_index_ms: u64,
    pub export_ms: u64,
    pub relation_spool_ms: u64,
    pub relation_spool_write_ms: u64,
    pub relation_symbols_ms: u64,
    pub symbol_modules_ms: u64,
    pub symbol_exports_ms: u64,
    pub symbol_type_index_ms: u64,
    pub symbol_overload_ms: u64,
    pub symbol_flat_ms: u64,
    pub symbol_cross_file_ms: u64,
    /// Cross-file propagation rounds that exhausted `max_propagation_depth`
    /// while still producing changes (0 when propagation converged or was
    /// disabled). Non-zero means the configured depth truncated chained
    /// return-type inference.
    pub propagation_not_converged: u64,
    pub export_spool_ms: u64,
    pub manifest_ms: u64,
    pub batch_overhead_ms: u64,
    pub state_projection_ms: u64,
    pub checkpoint_ms: u64,
    pub progress_ms: u64,
    pub batch_dispatch_ms: u64,
    pub write_commit_ms: u64,
    pub batches: usize,
    pub vector_store_calls: usize,
    pub entity_store_calls: usize,
    pub bm25_store_calls: usize,
    pub vector_txns_applied: u64,
    pub vector_points_written: u64,
    pub vector_wal_flushes: u64,
    pub vector_wal_txns: u64,
    pub vector_commit_wait_ms: u64,
    pub vector_hnsw_builds: u64,
    pub vector_hnsw_build_ms: u64,
    pub vector_checkpoints: u64,
    pub vector_checkpoint_ms: u64,
    pub bm25_commits: u64,
    pub bm25_documents: u64,
    pub bm25_document_ms: u64,
    pub bm25_commit_ms: u64,
    pub bm25_refresh_ms: u64,
    pub bm25_merge_ms: u64,
    pub bm25_staged_documents: u64,
    pub rss_after_scan_kb: u64,
    pub rss_after_batches_kb: u64,
    pub rss_after_relation_kb: u64,
    pub rss_final_kb: u64,
    pub rss_peak_batch_kb: u64,
    /// Process peak resident set in KiB since process start (`VmHWM`).
    ///
    /// Kernel high-water mark, so unlike the batch-gap samples it covers
    /// intra-batch transients. Unsampled platforms record zero.
    pub rss_peak_process_kb: u64,
    /// File-backed resident pages at the same four water marks.
    ///
    /// The page-cache component of the RSS waters above; the heap
    /// component is the difference. Unsampled platforms record zero.
    pub rss_file_after_scan_kb: u64,
    pub rss_file_after_batches_kb: u64,
    pub rss_file_after_relation_kb: u64,
    pub rss_file_final_kb: u64,
    /// Total source bytes fed into processing across all batches.
    ///
    /// Sum of scanned file sizes; the denominator for per-stage
    /// expansion factors (peak bytes per input byte).
    pub input_source_bytes: u64,
    /// Processing waves executed (byte-bounded sub-batches).
    ///
    /// Equals the manifest batch count when the byte budget is
    /// disabled; larger when waves split oversized batches.
    pub process_waves: u64,
    /// High-water mark of staged BM25 document bytes.
    pub bm25_staged_bytes_max: u64,
    /// Hits of the canned BM25 probe query after indexing.
    ///
    /// Same probe term on every run; guards the writer/commit changes
    /// against silent collection drift beyond the document count.
    pub bm25_probe_hits: u64,
    /// Governor actions (reclaim plus warn) taken at wave and batch gaps.
    pub rss_governor_actions: u64,
    /// Deferred commits forced by the staged-vector point bound.
    ///
    /// Zero when the bound never fires; proves the bound
    /// fires on vector-dense input.
    pub vector_forced_commits: u64,
    /// Waves processed under governor-reduced concurrency.
    ///
    /// Zero unless heap pressure escalates the process-wide governor; each
    /// reduction level halves effective concurrency (floor one).
    pub governor_throttled_batches: u64,
    pub vector_pending_points_max: u64,
    pub bm25_pending_documents_max: u64,
    pub vector_embed_ms: u64,
    pub vector_point_build_ms: u64,
    pub vector_metadata_ms: u64,
    pub vector_work_unit_ms: u64,
    pub vector_flush_ms: u64,
    pub vector_stage_push_ms: u64,
    pub vector_entity_lookup_ms: u64,
    pub vector_delay_ms: u64,
    pub vector_work_unit_queries: u64,
    pub vector_work_unit_query_ms: u64,
    pub vector_microbatches: u64,
    pub vector_chunk_rows: u64,
    pub vector_entity_mappings: u64,
    pub vector_staged_records_max: u64,

    pub relation_spool_entries: u64,
    pub relation_spool_bytes: u64,
    /// Bytes the scan retained from its fingerprint reads for the
    /// processing phase, under the wave-aligned budget.
    pub scan_retained_bytes: u64,
    /// Processing reads served from scan-retained bytes without a
    /// filesystem re-read. Zero means every file was re-read.
    pub scan_retained_hits: u64,
    /// Encoded checkpoint payload bytes written this run; compared
    /// against `relation_spool_bytes` it prices the checkpoint/spool
    /// double-write.
    pub checkpoint_encoded_bytes: u64,
    pub symbol_table_entries: u64,
    pub symbol_table_estimated_bytes: u64,
    /// Qualified keys persisted in the operation-local build store. Diagnostic
    /// only: they are not resident, so the comparison against
    /// `symbol_table_entries` is what shows the disk-backed saving.
    pub symbol_table_persisted_entries: u64,
    /// Resident container breakdown for the project symbol indexes. Pure
    /// metering: every container that grows with the entity or file count
    /// reports its entry count so a bound can be chosen from measured data.
    pub symbol_simple_name_buckets: u64,
    pub symbol_simple_name_entries: u64,
    pub symbol_entity_id_entries: u64,
    pub symbol_file_symbol_files: u64,
    pub symbol_file_symbol_names: u64,
    pub symbol_file_type_files: u64,
    pub symbol_file_type_names: u64,
    pub symbol_global_type_types: u64,
    pub symbol_global_type_members: u64,
    pub symbol_overload_sets: u64,
    pub symbol_overload_by_name_entries: u64,
    pub symbol_cross_file_entries: u64,
    pub symbol_call_frequency_entries: u64,
    pub symbol_wildcard_entries: u64,
    pub symbol_inference_cache_entries: u64,
    pub symbol_type_context_files: u64,
    pub symbol_negative_cache_entries: u64,
    pub symbol_resolution_cache_entries: u64,
    /// Directory-to-package routing entries (directory count, not file
    /// count: package ownership is registered per directory).
    pub symbol_dir_to_package_entries: u64,
    /// Index errors dropped from the detail list after the detail cap.
    /// The total error count stays exact as details plus this overflow.
    pub symbol_view_module_peak_entries: u64,
    pub symbol_view_module_peak_bytes: u64,
    pub symbol_view_name_peak_entries: u64,
    pub symbol_view_name_peak_bytes: u64,
    pub symbol_view_name_bucket_peak_candidates: u64,
    pub symbol_view_global_index_queries: u64,
    pub symbol_view_global_index_hits: u64,
    pub symbol_view_namespace_index_queries: u64,
    pub symbol_view_namespace_index_hits: u64,
    pub symbol_view_global_index_entries: u64,
    pub symbol_view_namespace_index_entries: u64,
    pub symbol_view_queries: u64,
    pub symbol_view_candidate_truncated: u64,
    /// Configured BM25 writer heap budget in bytes (writer-side knob).
    /// Recorded so the memory bound choice stays visible in the manifest;
    /// the writer itself flushes segments against this budget.
    pub bm25_writer_memory_budget_bytes: u64,
    /// On-disk size in bytes of the metadata database after the run
    /// (0 for the remote backend or when the file is unavailable).
    /// The bound lives on this disk growth, not on the heap.
    pub metadata_db_bytes: u64,
    /// Conditional `malloc_trim` calls issued at wave and batch gaps
    /// (only when the arena-trim threshold is configured).
    pub arena_trim_count: u64,
    /// AST subtrees skipped by the parser depth cap during the run
    /// (delta of the process-wide truncation counter).
    pub ast_truncated_subtrees: u64,
    /// Linear-growth symbol containers over their warning threshold
    /// (0-2: file-symbol table, directory-to-package routing).
    pub symbol_growth_warnings: u64,
    pub error_detail_truncated: u64,
    pub cross_file_candidate_truncated: u64,
    pub relation_nodes: u64,
    pub relation_edges: u64,
    pub relation_estimated_bytes: u64,
    pub relation_snapshot_entries: u64,
    pub relation_snapshot_estimated_bytes: u64,
    pub canonical_write_batches: u64,
    pub canonical_write_buffer_peak_bytes: u64,
    pub relation_shard_count: u64,
    pub relation_shard_directory_entries: u64,
    pub relation_shard_directory_estimated_bytes: u64,
    pub published_snapshot_entries: u64,
    pub export_spool_entries: u64,
    pub export_spool_bytes: u64,
    pub entity_id_map_entries: u64,
    pub entity_id_map_estimated_bytes: u64,
    /// Embedding-path chunk body bytes (sum of chunk texts).
    pub chunk_emb_body_bytes: u64,
    /// BM25-path chunk body bytes (sum of chunk texts).
    pub chunk_bm25_body_bytes: u64,
    /// Estimated bytes of group-shared fields duplicated on every chunk
    /// record row (file path, segment, entity refs/names/kinds, group
    /// title, keywords, chunk type).
    pub chunk_shared_field_bytes: u64,
    /// Body bytes of exact-duplicate chunk texts beyond the first copy.
    pub chunk_duplicate_body_bytes: u64,
    /// Number of exact-duplicate chunk texts beyond the first copy.
    pub chunk_duplicate_bodies: u64,
    /// High-water mark of chunk text bytes deep-cloned by the staging
    /// split within one batch. Reference-view staging keeps this at zero.
    pub chunk_staging_clone_bytes_max: u64,
    /// Accounted resident bytes of embedding-path chunks in the document
    /// chunk cache at the end of the batch loop.
    pub chunk_cache_emb_bytes: u64,
    /// Accounted resident bytes of BM25-path chunks in the document chunk
    /// cache at the end of the batch loop.
    pub chunk_cache_bm25_bytes: u64,
}

impl IndexStageTimings {
    /// Fold a before/after snapshot of the embedded vector engine into the
    /// stage record. Remote backends have no counters and stay at zero.
    pub fn record_vector_write_delta(
        &mut self,
        before: Option<VectorWriteMetrics>,
        after: Option<VectorWriteMetrics>,
    ) {
        let (Some(before), Some(after)) = (before, after) else {
            return;
        };
        let delta = |current: u64, previous: u64| current.saturating_sub(previous);
        self.vector_txns_applied = delta(after.txns_applied, before.txns_applied);
        self.vector_points_written = delta(after.points_upserted, before.points_upserted);
        self.vector_wal_flushes = delta(after.wal_flushes, before.wal_flushes);
        self.vector_wal_txns = delta(after.wal_txns_flushed, before.wal_txns_flushed);
        self.vector_commit_wait_ms =
            delta(after.apply_wait_nanos, before.apply_wait_nanos) / 1_000_000;
        self.vector_hnsw_builds = delta(after.hnsw_builds, before.hnsw_builds);
        self.vector_hnsw_build_ms =
            delta(after.hnsw_build_total_nanos, before.hnsw_build_total_nanos) / 1_000_000;
        self.vector_checkpoints = delta(after.checkpoints, before.checkpoints);
        self.vector_checkpoint_ms =
            delta(after.checkpoint_total_nanos, before.checkpoint_total_nanos) / 1_000_000;
    }

    /// Fold a before/after snapshot of the embedded fulltext writer into the
    /// stage record. Remote backends have no counters and stay at zero.
    pub fn record_fulltext_write_delta(
        &mut self,
        before: Option<FulltextWriteMetrics>,
        after: Option<FulltextWriteMetrics>,
    ) {
        let (Some(before), Some(after)) = (before, after) else {
            return;
        };
        let delta = |current: u64, previous: u64| current.saturating_sub(previous);
        self.bm25_commits = delta(after.commits, before.commits);
        self.bm25_documents = delta(after.documents, before.documents);
        self.bm25_document_ms = delta(after.document_nanos, before.document_nanos) / 1_000_000;
        self.bm25_commit_ms = delta(after.commit_nanos, before.commit_nanos) / 1_000_000;
        self.bm25_refresh_ms = delta(after.refresh_nanos, before.refresh_nanos) / 1_000_000;
        self.bm25_merge_ms = delta(after.merge_nanos, before.merge_nanos) / 1_000_000;
        self.bm25_staged_documents = delta(after.staged_documents, before.staged_documents);
    }

    /// Fold the storage coordinator's vector-stage counters into the stage
    /// record. The counters cover one full-index run and are reset at its
    /// start.
    pub fn record_vector_stage_metrics(&mut self, metrics: VectorStageMetrics) {
        let millis = |nanos: u64| nanos / 1_000_000;
        self.vector_embed_ms = millis(metrics.embed_nanos);
        self.vector_point_build_ms = millis(metrics.point_build_nanos);
        self.vector_metadata_ms = millis(metrics.metadata_nanos);
        self.vector_work_unit_ms = millis(metrics.work_unit_nanos);
        self.vector_flush_ms = millis(metrics.flush_nanos);
        self.vector_stage_push_ms = millis(metrics.stage_push_nanos);
        self.vector_entity_lookup_ms = millis(metrics.entity_lookup_nanos);
        self.vector_delay_ms = millis(metrics.delay_nanos);
        self.vector_work_unit_queries = metrics.work_unit_queries;
        self.vector_work_unit_query_ms = millis(metrics.work_unit_query_nanos);
        self.vector_microbatches = metrics.microbatches;
        self.vector_chunk_rows = metrics.chunk_rows;
        self.vector_entity_mappings = metrics.entity_mappings;
        self.vector_staged_records_max = metrics.staged_records_max;
    }
}

/// Indexing result summary
#[derive(Debug, Clone)]
pub struct IndexResult {
    /// Total files processed
    pub total_files: usize,
    /// Files successfully indexed
    pub indexed_files: usize,
    /// Files that failed
    pub failed_files: usize,
    /// Files that completed "successfully" but produced degraded content:
    /// lossy decoding (U+FFFD) or zero entities and zero chunks.
    pub degraded_files: usize,
    /// Files with deterministic failures that were skipped without retry
    /// (unsupported language, drifted or undecodable content). Separate from
    /// `failed_files`, which only counts transient failures kept for resume.
    pub skipped_permanent: usize,
    /// Total entities extracted
    pub total_entities: usize,
    /// Total relations extracted
    pub total_relations: usize,
    /// Total vectors stored
    pub total_vectors: usize,
    /// Total tokens used for embedding
    pub total_tokens: u64,
    /// Whether a backend circuit breaker (vector store or LLM service)
    /// opened during this run, meaning writes or summaries were rejected by
    /// an outage rather than by per-file content failures.
    pub circuit_open: bool,
    /// Execution outcome (Success or Incomplete)
    pub outcome: IndexExecutionOutcome,
    /// Elapsed time in milliseconds
    pub elapsed_ms: u64,
    /// Per-stage wall-clock accounting for the run.
    pub stages: IndexStageTimings,
}

impl Default for IndexResult {
    fn default() -> Self {
        Self {
            total_files: 0,
            indexed_files: 0,
            failed_files: 0,
            degraded_files: 0,
            skipped_permanent: 0,
            total_entities: 0,
            total_relations: 0,
            total_vectors: 0,
            total_tokens: 0,
            circuit_open: false,
            outcome: IndexExecutionOutcome::Success,
            elapsed_ms: 0,
            stages: IndexStageTimings::default(),
        }
    }
}

impl IndexResult {
    /// Create a new empty result
    pub fn new() -> Self {
        Self::default()
    }

    /// Get success rate as percentage
    pub fn success_rate(&self) -> f32 {
        if self.total_files == 0 {
            return 100.0;
        }
        (self.indexed_files as f32 / self.total_files as f32) * 100.0
    }

    /// Check if indexing was completely successful
    pub fn is_success(&self) -> bool {
        self.outcome == IndexExecutionOutcome::Success
    }

    /// Get error messages (only populated when outcome is Incomplete)
    pub fn errors(&self) -> &[String] {
        match &self.outcome {
            IndexExecutionOutcome::Success => &[],
            IndexExecutionOutcome::Incomplete { errors } => errors,
        }
    }

    /// Format summary for logging
    pub fn format_summary(&self) -> String {
        let mut summary = format!(
            "Indexed {}/{} files ({} degraded, {} permanently skipped), {} entities, {} relations, {} vectors in {}ms",
            self.indexed_files,
            self.total_files,
            self.degraded_files,
            self.skipped_permanent,
            self.total_entities,
            self.total_relations,
            self.total_vectors,
            self.elapsed_ms
        );
        if self.circuit_open {
            summary.push_str(" (circuit breaker open)");
        }
        summary
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_index_result_default() {
        let result = IndexResult::default();
        assert_eq!(result.total_files, 0);
        assert_eq!(result.indexed_files, 0);
        assert_eq!(result.failed_files, 0);
        assert_eq!(result.success_rate(), 100.0);
    }

    #[test]
    fn test_success_rate() {
        let result = IndexResult {
            total_files: 100,
            indexed_files: 90,
            failed_files: 10,
            ..Default::default()
        };
        assert_eq!(result.success_rate(), 90.0);
    }

    #[test]
    fn test_is_success() {
        let _result = IndexResult {
            total_files: 10,
            indexed_files: 10,
            failed_files: 0,
            ..Default::default()
        };
    }
}
