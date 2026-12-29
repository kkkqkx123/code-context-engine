//! Unified searcher implementation
//!
//! Provides a unified search interface that combines vector retrieval,
//! BM25 enhancement, and result ranking into a cohesive search flow.
//!
//! # Pipeline invariants
//!
//! Every execution strategy runs the same stage contract:
//! retrieval (with glob and content-type filtering plus over-fetch refill)
//! → (hybrid: alignment-key completion + entity expansion + weighted fusion) →
//! optional score normalization → SQLite enrichment → post-processing
//! (rerank, sort, filter, threshold).
//!
//! - SQLite enrichment is always the last data-shaping step before
//!   post-processing: fusion, filtering and normalization only need
//!   index-carried fields (scores, entity/segment ids, file_path), so the
//!   expensive content lookups run once, on the surviving candidate set.
//!   The one earlier metadata read is the identifier-only key completion,
//!   which exists because fusion cannot align a candidate whose payload lost
//!   its entity/segment linkage; it touches identifiers only and is bounded.
//! - When `config.score.enable` is set, normalization applies uniformly to
//!   all strategies, so the final `result.min_score` threshold observes one
//!   score scale regardless of recall mode.

use std::sync::{Arc, Mutex};

use cce_config::project_registry::ProjectScope;

use crate::index::vector_store::VectorStore;
use crate::index::vector_store::{FulltextStore, MetadataStore};
use crate::query::CachedEmbedder;
use crate::query::cache::{CacheKey, QueryCache};
use crate::query::error::QueryError;
use crate::query::error::Result;
use crate::query::filter::QueryFilter;
use crate::query::ranking::{LlmReranker, PluginReranker, ScoreSorter, ThresholdFilter};
use crate::query::types::{
    ExecutionStrategy, QueryOptions, QueryResult, QueryStageTimings, SearchResult,
};
use cce_llm_client::OpenAICompatibleProvider;
use cce_metrics::{SearchMetrics, SearchType};

use super::search_builder::SearcherBuilder;

fn record_query_stages(
    stages: &Arc<Mutex<QueryStageTimings>>,
    update: impl FnOnce(&mut QueryStageTimings),
) {
    let mut guard = stages
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    update(&mut guard);
}

/// Unified searcher
///
/// Combines vector retrieval and BM25 enhancement into a single search flow.
/// Vector retrieval is the core, BM25 is used for enhancement only.
#[derive(Clone)]

pub struct Searcher {
    /// Vector backend used by DenseRetrieval strategy
    pub(crate) vector: VectorStore,
    pub(crate) embedder: Arc<CachedEmbedder<OpenAICompatibleProvider>>,
    pub(crate) fulltext: FulltextStore,
    /// Relation backend for the epoch view and chunk content lookup (optional)
    pub(crate) metadata_store: Option<MetadataStore>,
    /// Immutable project scope binding project_id and project_group_id.
    pub(crate) scope: ProjectScope,
    /// Reranker for LLM-based reranking
    pub(crate) reranker: Arc<LlmReranker>,
    /// Reranker backed by `Rerank`-capability plugins
    pub(crate) plugin_reranker: Arc<PluginReranker>,
    /// Plugin registry for the query-side capabilities (`QueryRewrite` /
    /// `Fusion` / `ResultFilter`).
    pub(crate) plugin_registry: Option<Arc<cce_plugin::PluginRegistry>>,
    /// Score sorter for result ranking
    pub(crate) score_sorter: Arc<ScoreSorter>,
    /// Threshold filter for result filtering
    pub(crate) threshold_filter: Arc<ThresholdFilter>,
    /// Optional search metrics collector
    pub(crate) search_metrics: Option<Arc<SearchMetrics>>,
    /// Shared query result cache. Clones share the underlying store,
    /// so every searcher handed the same instance populates one cache.
    pub(crate) cache: crate::query::cache::QueryCache,
    /// Estimator for annotation budgets, derived from the chat model
    /// the results are consumed by. `None` keeps annotation config's
    /// own default; the embedder's estimator never stamps it.
    pub(crate) annotation_token_estimator: Option<Arc<cce_utils::token_estimation::TokenEstimator>>,
}

/// Expand multi-entity results into single-entity results for entity-level fusion.
///
/// A single chunk may contain multiple entities. Before hybrid fusion, we expand
/// such results so each entity gets its own entry with the same score. This enables
/// entity-level alignment in fusion instead of chunk-level alignment.
///
/// Results with 0 or 1 entity_ids are passed through unchanged.
///
/// Defined in `primitives::fusion` (fusion enforces the expansion contract
/// itself); re-exported here to keep the historical import path stable.
pub use crate::query::retrieval::primitives::fusion::expand_multi_entity_results;

impl Searcher {
    /// Create a new searcher builder with a required project scope
    ///
    /// # Example
    ///
    /// ```ignore
    /// let builder = Searcher::builder(vector, embedder, fulltext, scope);
    /// ```
    pub(crate) fn builder(
        vector: VectorStore,
        embedder: Arc<OpenAICompatibleProvider>,
        fulltext: FulltextStore,
        scope: ProjectScope,
    ) -> SearcherBuilder {
        SearcherBuilder::new(vector, embedder, fulltext, scope)
    }

    /// Fulltext backend enum backing this searcher.
    pub fn fulltext_store(&self) -> FulltextStore {
        self.fulltext.clone()
    }

    /// Relation backend enum backing this searcher.
    pub fn metadata_store(&self) -> Option<MetadataStore> {
        self.metadata_store.clone()
    }

    /// Shared handle to the result cache backing this searcher.
    ///
    /// Clones share the underlying store, so warming this handle (for
    /// example from the retry path) is visible to every searcher query.
    pub fn cache_handle(&self) -> QueryCache {
        self.cache.clone()
    }

    /// Extract the fulltext backend from a searcher reference (used by strategy factory).
    ///
    /// This static method provides access to the fulltext backend for the BM25 recall strategy,
    /// avoiding circular dependency between Searcher and strategies.
    pub fn extract_fulltext_store(searcher: &Self) -> FulltextStore {
        searcher.fulltext.clone()
    }

    /// Execute search with given options
    ///
    /// Loads the active epoch view itself. Callers that already resolved a
    /// [`QueryFilter`] (query cache, retry replay) should use
    /// [`Searcher::search_with_view`] to avoid a second manifest read.
    pub async fn search(&self, options: &QueryOptions) -> Result<QueryResult> {
        let filter_started = std::time::Instant::now();
        let query_filter = self.load_query_filter(options.project_id).await?;
        let filter_ms = filter_started.elapsed().as_millis() as u64;
        let mut result = self.search_with_view(options, &query_filter).await?;
        result.stages.filter_ms = filter_ms;
        Ok(result)
    }

    /// Execute search against a caller-resolved epoch view.
    pub async fn search_with_view(
        &self,
        options: &QueryOptions,
        query_filter: &QueryFilter,
    ) -> Result<QueryResult> {
        let project_id = self.scope.project_id();
        if project_id != options.project_id {
            return Err(QueryError::config(&format!(
                "Searcher is bound to project {project_id}, but query requested project {}",
                options.project_id
            )));
        }
        if options.sources.is_empty() {
            return Err(QueryError::invalid(
                "at least one search source (vector, bm25) must be enabled",
            ));
        }
        let start = std::time::Instant::now();

        // Query rewriting and strategy selection run inside the compute
        // closure: the cache key is the pre-rewrite identity (what the next
        // identical request looks up). Concurrent identical queries
        // single-flight onto one computation, so they do not each queue
        // behind the shared LLM rate limiter.
        let key_started = std::time::Instant::now();
        let key = CacheKey::from_options_with_view(options, query_filter);
        let key_ms = key_started.elapsed().as_millis() as u64;
        let stage_timings = Arc::new(Mutex::new(QueryStageTimings::default()));
        {
            let mut guard = stage_timings
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.cache_key_ms = key_ms;
        }
        let compute_stages = Arc::clone(&stage_timings);
        let mut result = self
            .cache
            .get_or_compute(key, || async move {
                let rewrite_started = std::time::Instant::now();
                let mut effective = options.clone();
                if effective.config.plugin.rewrite_enabled {
                    effective = self.apply_query_rewrite(effective).await?;
                }
                let rewrite_ms = rewrite_started.elapsed().as_millis() as u64;
                record_query_stages(&compute_stages, |timings| {
                    timings.rewrite_ms = rewrite_ms;
                });

                let strategy = effective.execution_strategy();
                let results = self
                    .execute_search_flow(&effective, &strategy, query_filter, &compute_stages)
                    .await?;

                tracing::trace!(
                    strategy = %strategy,
                    result_count = results.len(),
                    "Search completed"
                );

                Ok(QueryResult {
                    total: results.len(),
                    items: results,
                    elapsed_ms: 0,
                    sources: vec![strategy.to_string()],
                    planned_sub_queries: 1,
                    executed_sub_queries: 1,
                    succeeded_sub_queries: 1,
                    sub_query_cache_hits: 0,
                    failed_sub_queries: Vec::new(),
                    sub_query_stats: Vec::new(),
                    cacheable: true,
                    from_cache: false,
                    stages: QueryStageTimings::default(),
                })
            })
            .await?;

        result.stages = *stage_timings
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        result.elapsed_ms = start.elapsed().as_millis() as u64;
        if result.from_cache {
            result.executed_sub_queries = 0;
            result.sub_query_cache_hits = 1;
        }

        // Record search metrics with query type distribution. `sources` holds
        // the display form (hybrid includes fusion weights); the metric label
        // is the bare strategy name.
        if let Some(metrics) = &self.search_metrics {
            let label = result.sources.first().map(String::as_str).unwrap_or("");
            let search_type = SearchType::from_label(label)
                .or_else(|| label.split('(').next().and_then(SearchType::from_label));
            metrics.record_search(start.elapsed().as_secs_f64() * 1000.0, search_type);
        }

        Ok(result)
    }

    /// Execute the complete search flow, dispatching per strategy.
    async fn execute_search_flow(
        &self,
        options: &QueryOptions,
        strategy: &ExecutionStrategy,
        query_filter: &QueryFilter,
        stages: &Arc<Mutex<QueryStageTimings>>,
    ) -> Result<Vec<SearchResult>> {
        tracing::trace!(
            epoch = query_filter.epoch_value(),
            "Using query filter with epoch"
        );
        match strategy {
            ExecutionStrategy::Bm25Recall => {
                self.run_bm25_recall(options, query_filter, stages).await
            }
            ExecutionStrategy::HybridRecall {
                vector_weight,
                bm25_weight,
            } => {
                self.run_hybrid_recall(options, query_filter, *vector_weight, *bm25_weight, stages)
                    .await
            }
            ExecutionStrategy::DenseRecall => {
                self.run_vector_recall(options, query_filter, stages).await
            }
        }
    }

    /// Pure BM25 keyword recall (no vector dependency).
    async fn run_bm25_recall(
        &self,
        options: &QueryOptions,
        query_filter: &QueryFilter,
        stages: &Arc<Mutex<QueryStageTimings>>,
    ) -> Result<Vec<SearchResult>> {
        use crate::query::retrieval::strategies::RecallAlgorithm;

        tracing::trace!("Starting pure BM25 recall");
        let retrieval_start = std::time::Instant::now();

        let strategy = RecallAlgorithm::Bm25.create_strategy(self);
        let outcome = strategy.retrieve(options, query_filter).await;
        let bm25_ms = retrieval_start.elapsed().as_millis() as u64;
        record_query_stages(stages, |timings| timings.bm25_retrieval_ms = bm25_ms);
        let mut results = outcome.results?;

        tracing::trace!(
            count = results.len(),
            elapsed_ms = bm25_ms,
            "BM25 recall completed"
        );

        // Glob and content-type filtering already runs inside the strategy
        // with over-fetch refill, so no post-retrieval filter here.
        self.apply_score_normalization(&mut results, options);
        let post_started = std::time::Instant::now();
        self.enrich_results(
            &mut results,
            options.project_id,
            query_filter,
            options.config.result.max_content_tokens,
            options.with_source,
            "bm25",
        )
        .await;
        let results = self.post_process_results(results, options).await;
        let post_ms = post_started.elapsed().as_millis() as u64;
        record_query_stages(stages, |timings| timings.post_process_ms = post_ms);
        results
    }

    /// Hybrid recall: vector + BM25 parallel paths, fused by weighted normalization.
    async fn run_hybrid_recall(
        &self,
        options: &QueryOptions,
        query_filter: &QueryFilter,
        vector_weight: f32,
        bm25_weight: f32,
        stages: &Arc<Mutex<QueryStageTimings>>,
    ) -> Result<Vec<SearchResult>> {
        use crate::query::retrieval::primitives::{
            HybridFusionConfig, fuse_hybrid_results_with_stats,
        };
        use crate::query::retrieval::strategies::RecallAlgorithm;

        tracing::trace!(
            vector_weight = vector_weight,
            bm25_weight = bm25_weight,
            "Starting hybrid recall (vector + BM25 parallel)"
        );

        let retrieve = |algo: RecallAlgorithm| async move {
            let strategy = algo.create_strategy(self);
            let start = std::time::Instant::now();
            let outcome = strategy.retrieve(options, query_filter).await;
            let elapsed_ms = start.elapsed().as_millis() as u64;
            match &outcome.results {
                Ok(r) => tracing::trace!(
                    path = %algo,
                    count = r.len(),
                    elapsed_ms,
                    "Recall path completed"
                ),
                Err(e) => tracing::warn!(
                    path = %algo,
                    error = %e,
                    elapsed_ms,
                    "Recall path failed"
                ),
            }
            (outcome, elapsed_ms)
        };

        let (vector_attempt, bm25_attempt) = tokio::join!(
            retrieve(RecallAlgorithm::Dense),
            retrieve(RecallAlgorithm::Bm25)
        );
        let (vector_outcome, _) = vector_attempt;
        let (bm25_outcome, bm25_elapsed) = bm25_attempt;
        record_query_stages(stages, |timings| {
            timings.embedding_ms = vector_outcome.embedding_ms;
            timings.embedding_provider_ms = vector_outcome.embedding_provider_ms;
            timings.embedding_first_ms = vector_outcome.embedding_first_ms;
            timings.embedding_overhead_ms = vector_outcome.embedding_overhead_ms;
            timings.embedding_cache_hits = vector_outcome.embedding_cache_hits;
            timings.vector_search_ms = vector_outcome.vector_search_ms;
            timings.bm25_retrieval_ms = bm25_elapsed;
            timings.recall_rounds = vector_outcome.recall_rounds;
        });

        // Both paths must succeed — never degrade one to the other.
        // Genuine configuration errors pass through unchanged so they are
        // not mislabeled as transient; runtime failures become retryable.
        let mut vector_results = vector_outcome.results.map_err(|e| {
            if e.is_config_error() {
                e
            } else {
                QueryError::retryable("vector", format!("Vector recall path failed: {e}"))
            }
        })?;
        let mut bm25_results = bm25_outcome.results.map_err(|e| {
            if e.is_config_error() {
                e
            } else {
                QueryError::retryable("bm25", format!("BM25 recall path failed: {e}"))
            }
        })?;

        let fusion_started = std::time::Instant::now();

        // Fusion derives alignment keys from index-carried fields only, so a
        // candidate whose payload lost its entity/segment linkage is
        // unmatchable even when the metadata store still knows the mapping.
        // Complete those keys here, before fusion; bodies stay untouched and
        // the single full enrichment still runs on the fused survivors.
        self.complete_alignment_keys(
            &mut vector_results,
            options.project_id,
            query_filter,
            "vector",
        )
        .await;
        self.complete_alignment_keys(&mut bm25_results, options.project_id, query_filter, "bm25")
            .await;

        // Expand multi-entity results before fusion for entity-level alignment.
        // Fusion consumes only index-carried fields (scores, entity/segment
        // ids), so SQLite enrichment runs once after fusion, on the surviving
        // candidate set.
        let vector_results = expand_multi_entity_results(vector_results);
        let bm25_results = expand_multi_entity_results(bm25_results);

        // The per-request weights arrive via the execution strategy (static
        // config refined by query-intent resolution); the algorithm and the
        // runtime switches come straight from `[search.fusion]` so new
        // file-side switches propagate without touching this call site.
        let fusion_config = HybridFusionConfig {
            vector_weight,
            bm25_weight,
            ..options.config.fusion.clone()
        };
        // Plugin fusion-weight override (Fusion capability).
        let fusion_config = if options.config.plugin.fusion_enabled {
            self.apply_fusion_override(
                options,
                fusion_config,
                vector_results.len(),
                bm25_results.len(),
            )
            .await
        } else {
            fusion_config
        };
        let (mut fused_results, alignment_stats) =
            fuse_hybrid_results_with_stats(vector_results, bm25_results, &fusion_config);
        if let Some(metrics) = &self.search_metrics {
            metrics.record_hybrid_alignment(
                alignment_stats.vector_keys,
                alignment_stats.bm25_keys,
                alignment_stats.matched_keys,
                alignment_stats.unalignable(),
            );
        }
        let fusion_ms = fusion_started.elapsed().as_millis() as u64;
        record_query_stages(stages, |timings| timings.fusion_ms = fusion_ms);
        tracing::trace!(
            count = fused_results.len(),
            elapsed_ms = fusion_ms,
            "Hybrid fusion completed"
        );

        let post_started = std::time::Instant::now();
        self.enrich_results(
            &mut fused_results,
            options.project_id,
            query_filter,
            options.config.result.max_content_tokens,
            options.with_source,
            "hybrid",
        )
        .await;
        let results = self.post_process_results(fused_results, options).await;
        let post_ms = post_started.elapsed().as_millis() as u64;
        record_query_stages(stages, |timings| timings.post_process_ms = post_ms);
        results
    }

    /// Upper bound on candidates per path whose alignment keys are completed
    /// before fusion.
    ///
    /// The pass costs one batched metadata query per path; the cap keeps that
    /// cost fixed instead of scaling with the (over-fetched) candidate set.
    const MAX_KEY_COMPLETION_CANDIDATES: usize = 200;

    /// Complete path-local alignment keys from the metadata store before fusion.
    ///
    /// A key is path-local when it degrades to the chunk id: either no
    /// entity/segment at all, or the index's chunk-id `segment_id` fallback.
    /// Such candidates can never match the other recall path, even though the
    /// chunk record usually still carries the real entity/segment linkage
    /// (the full enrichment fills it, but only after fusion).
    ///
    /// Only identifiers are completed here — `entity_ids` and a meaningful
    /// `segment_id`. Content, scores and line ranges are left alone, and the
    /// single full enrichment still runs once on the fused survivors, so this
    /// pass cannot change what a hit displays.
    ///
    /// Fails soft by design: without a metadata store, on a failed query, or
    /// when the record carries nothing usable, the candidate keeps its
    /// current key and fusion behaves exactly as before.
    async fn complete_alignment_keys(
        &self,
        results: &mut [SearchResult],
        project_id: i64,
        query_filter: &QueryFilter,
        path: &'static str,
    ) {
        use crate::query::retrieval::primitives::{
            complete_keys_from_records, get_chunk_records_from_store, is_alignable,
        };

        let Some(store) = &self.metadata_store else {
            return;
        };
        let mut ids: Vec<String> = Vec::new();
        for result in results.iter() {
            if is_alignable(&result.entity_ids, result.segment_id.as_deref(), &result.id) {
                continue;
            }
            if ids.len() >= Self::MAX_KEY_COMPLETION_CANDIDATES {
                break;
            }
            if !ids.contains(&result.id) {
                ids.push(result.id.clone());
            }
        }
        if ids.is_empty() {
            return;
        }
        let records =
            match get_chunk_records_from_store(store, &ids, project_id, query_filter).await {
                Ok(Some(records)) => records,
                Ok(None) => {
                    tracing::debug!(
                        path,
                        looked_up = ids.len(),
                        "Key completion skipped: no records"
                    );
                    return;
                }
                Err(error) => {
                    tracing::debug!(path, looked_up = ids.len(), %error, "Key completion degraded");
                    return;
                }
            };
        let outcome = complete_keys_from_records(results, &records);
        tracing::trace!(
            path,
            candidates = outcome.candidates,
            looked_up = ids.len(),
            completed = outcome.completed,
            still_unalignable = outcome.still_unalignable,
            "Completed path-local alignment keys before fusion"
        );
    }

    /// Single-path dense vector recall over chunk embeddings.
    async fn run_vector_recall(
        &self,
        options: &QueryOptions,
        query_filter: &QueryFilter,
        stages: &Arc<Mutex<QueryStageTimings>>,
    ) -> Result<Vec<SearchResult>> {
        use crate::query::retrieval::strategies::RecallAlgorithm;

        let recall_algo = RecallAlgorithm::Dense;
        let retrieval = recall_algo.create_strategy(self);
        tracing::trace!(algorithm = %recall_algo, "Starting retrieval");
        let retrieval_start = std::time::Instant::now();
        let outcome = retrieval.retrieve(options, query_filter).await;
        record_query_stages(stages, |timings| {
            timings.embedding_ms = outcome.embedding_ms;
            timings.embedding_provider_ms = outcome.embedding_provider_ms;
            timings.embedding_first_ms = outcome.embedding_first_ms;
            timings.embedding_overhead_ms = outcome.embedding_overhead_ms;
            timings.embedding_cache_hits = outcome.embedding_cache_hits;
            timings.vector_search_ms = outcome.vector_search_ms;
            timings.recall_rounds = outcome.recall_rounds;
        });
        let mut results = outcome.results.map_err(|e| {
            QueryError::retryable(
                &recall_algo.to_string(),
                format!("{} retrieval failed: {}", recall_algo, e),
            )
        })?;
        tracing::trace!(
            count = results.len(),
            elapsed_ms = retrieval_start.elapsed().as_millis(),
            "Retrieval completed"
        );

        // Strategy-level filtering already refilled filtered slots.
        self.apply_score_normalization(&mut results, options);
        let post_started = std::time::Instant::now();
        self.enrich_results(
            &mut results,
            options.project_id,
            query_filter,
            options.config.result.max_content_tokens,
            options.with_source,
            "dense",
        )
        .await;
        let results = self.post_process_results(results, options).await;
        let post_ms = post_started.elapsed().as_millis() as u64;
        record_query_stages(stages, |timings| timings.post_process_ms = post_ms);
        results
    }

    /// Legacy glob entry kept for tests and fallback paths.
    /// Optional score normalization, applied uniformly across all strategies
    /// when `config.score.enable` is set so the final threshold sees one
    /// score scale. Fields carrying the same raw score (`vector_score`,
    /// `bm25_score`) are mirrored; fields that already diverged from the
    /// effective score stay untouched.
    fn apply_score_normalization(&self, results: &mut [SearchResult], options: &QueryOptions) {
        if !options.config.score.enable || results.is_empty() {
            return;
        }
        tracing::trace!(
            strategy = ?options.config.score.strategy,
            "Applying score normalization"
        );
        let mut scores: Vec<f32> = results.iter().map(|r| r.score).collect();
        if let Err(e) =
            crate::query::boost::normalize_scores(&mut scores, &options.config.score.strategy)
        {
            tracing::warn!(error = %e, "Score normalization failed, using unnormalized scores");
            return;
        }
        for (result, new_score) in results.iter_mut().zip(scores) {
            let old = result.score;
            result.score = new_score;
            if (result.vector_score - old).abs() <= f32::EPSILON {
                result.vector_score = new_score;
            }
            if result
                .bm25_score
                .is_some_and(|b| (b - old).abs() <= f32::EPSILON)
            {
                result.bm25_score = Some(new_score);
            }
        }
    }

    /// Batch-enrich results from relation-store chunk records (content/snippet,
    /// line ranges, kind, entity fallback). Lookup failures degrade to
    /// reference results; enrichment is data-only and never fails the request.
    /// Without a relation store empty bodies still downgrade honestly instead
    /// of keeping a full state with no content.
    /// Enrich the merged candidate list of an aggregated search exactly
    /// once, after sub-query recall stayed content-free. The merged
    /// representative of each dedup key is the only item whose body can
    /// reach rerank and the caller, so one pass over the merged list
    /// replaces one full pass per sub-query.
    pub(crate) async fn enrich_merged_results(
        &self,
        results: &mut Vec<SearchResult>,
        options: &QueryOptions,
        query_filter: &QueryFilter,
    ) {
        self.enrich_results(
            results,
            options.project_id,
            query_filter,
            options.config.result.max_content_tokens,
            true,
            "aggregated",
        )
        .await;
    }

    async fn enrich_results(
        &self,
        results: &mut Vec<SearchResult>,
        project_id: i64,
        query_filter: &QueryFilter,
        max_content_tokens: usize,
        with_source: bool,
        path: &'static str,
    ) {
        if !with_source {
            // Recall-only pass: complete alignment identifiers so dedup
            // and merging key on the same entity linkage the full
            // enrichment would provide, without reading chunk bodies.
            self.complete_alignment_keys(results, project_id, query_filter, path)
                .await;
            return;
        }
        use crate::query::retrieval::primitives::{
            enrich_results as enrich_results_batch, get_chunk_records_from_store,
            resolve_project_root_from_store,
        };

        if results.is_empty() {
            return;
        }
        let estimator = self.embedder.token_estimator();
        let Some(store) = &self.metadata_store else {
            crate::query::retrieval::primitives::downgrade_empty_bodies(results, &estimator);
            return;
        };
        let point_ids: Vec<String> = results.iter().map(|r| r.id.clone()).collect();
        let records =
            match get_chunk_records_from_store(store, &point_ids, project_id, query_filter).await {
                Ok(Some(records)) => records,
                Ok(None) => {
                    crate::query::retrieval::primitives::downgrade_empty_bodies(
                        results, &estimator,
                    );
                    return;
                }
                Err(e) => {
                    tracing::warn!("Chunk enrichment failed: {e}");
                    crate::query::retrieval::primitives::downgrade_empty_bodies(
                        results, &estimator,
                    );
                    return;
                }
            };
        let project_root = resolve_project_root_from_store(store, project_id).await;
        enrich_results_batch(
            results,
            &records,
            project_root.as_deref(),
            max_content_tokens,
            &estimator,
        );
    }
}
