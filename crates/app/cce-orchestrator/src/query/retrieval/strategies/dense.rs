//! Dense retrieval strategy
//!
//! Orchestrates dense vector semantic search by combining low-level DenseRetrieval
//! (core layer) with embedder and searcher dependencies from the high-level layer.
//!
//! This strategy is suitable for:
//! - Semantic similarity search via vector embeddings
//! - Environments with access to embedder and vector backend
//! - Dense-only search mode

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;

use crate::query::error::Result;
use crate::query::filter::QueryFilter;
use crate::query::retrieval::core::dense::DenseRetrieval;
use crate::query::retrieval::primitives::{GlobFilter, RecallBudget};
use crate::query::types::{QueryOptions, SearchResult};
use cce_llm::EmbeddingProvider as _;
use cce_storage_common::{FetchAmplifyConfig, SearchFilter};
use cce_types::PointKind;

/// Raw dense retrieval result with per-call timing.
pub(super) struct DenseRetrievalOutcome {
    pub results: Result<Vec<SearchResult>>,
    pub embedding_ms: u64,
    pub embedding_provider_ms: u64,
    pub embedding_first_ms: u64,
    pub embedding_overhead_ms: u64,
    pub embedding_cache_hits: u64,
    pub vector_search_ms: u64,
    /// Number of vector search rounds actually executed by the refill loop.
    pub recall_rounds: usize,
}

/// Dense retrieval strategy — orchestrates embedder + vector search
///
/// Combines embedder service with core DenseRetrieval to provide
/// semantic search capabilities. This strategy layer handles:
/// - Query embedding computation
/// - Filter construction from options
/// - Adaptive refill when post-retrieval filters drop candidates
#[derive(Clone)]
pub struct DenseStrategy {
    dense_retrieval: DenseRetrieval,
    searcher: Arc<crate::query::Searcher>,
}

impl DenseStrategy {
    pub fn new(searcher: &crate::query::Searcher) -> Self {
        Self {
            dense_retrieval: DenseRetrieval::new(searcher.vector.clone()),
            searcher: Arc::new(searcher.clone()),
        }
    }

    /// Execute dense vector retrieval with embedding computation
    ///
    /// Returns raw search results with basic fields populated. Enrichment
    /// (content, snippet, line numbers, entity mapping) is applied later in
    /// the search pipeline.
    pub(super) async fn retrieve(
        &self,
        options: &QueryOptions,
        query_filter: &QueryFilter,
    ) -> DenseRetrievalOutcome {
        // Step 1: Compute query embedding. An over-limit query is
        // truncated to the admission ceiling and retried once instead
        // of failing the whole search; the outcome is marked on the
        // results below.
        let embedding_started = Instant::now();
        let mut query_truncated = false;
        let query_embedding = match self.searcher.embedder.embed_one(&options.query).await {
            Ok(embedding) => embedding,
            Err(error) => {
                let truncated =
                    truncate_over_limit_query(&self.searcher.embedder, &options.query, &error);
                match truncated {
                    Some(shortened) => match self.searcher.embedder.embed_one(&shortened).await {
                        Ok(embedding) => {
                            query_truncated = true;
                            embedding
                        }
                        Err(retry_error) => {
                            return DenseRetrievalOutcome {
                                results: Err(crate::query::error::QueryError::Vector(retry_error)),
                                embedding_ms: embedding_started.elapsed().as_millis() as u64,
                                embedding_provider_ms: 0,
                                embedding_first_ms: 0,
                                embedding_overhead_ms: 0,
                                embedding_cache_hits: 0,
                                vector_search_ms: 0,
                                recall_rounds: 0,
                            };
                        }
                    },
                    None => {
                        return DenseRetrievalOutcome {
                            results: Err(crate::query::error::QueryError::Vector(error)),
                            embedding_ms: embedding_started.elapsed().as_millis() as u64,
                            embedding_provider_ms: 0,
                            embedding_first_ms: 0,
                            embedding_overhead_ms: 0,
                            embedding_cache_hits: 0,
                            vector_search_ms: 0,
                            recall_rounds: 0,
                        };
                    }
                }
            }
        };
        let embedding_ms = embedding_started.elapsed().as_millis() as u64;
        let embedding_timing = self.searcher.embedder.last_embedding_timing();

        // Step 2: Build filter from options and apply epoch filtering.
        let mut filter = build_search_filter(options, self.searcher.scope.project_group_id());
        filter = query_filter.apply_to_search_filter(filter);

        // Step 3: Plan the fetch budget. Glob patterns and directory prefix are
        // post-filters that can drop candidates; content-type and category
        // markers are indexed and pushed into storage, so they do not count
        // toward the refill decision.
        let vector_config = &options.config.vector;
        let recall_config = &options.config.recall;
        let has_post_filter = !options.include_patterns.is_empty()
            || !options.exclude_patterns.is_empty()
            || options.directory_prefix.is_some();
        let budget = RecallBudget::new(vector_config.top_k, has_post_filter, recall_config);
        let fetch_amplify = FetchAmplifyConfig {
            factor: recall_config.storage_over_fetch_factor,
            ceiling: recall_config.storage_fetch_ceiling,
        };

        // Step 4: Adaptive refill. Compute the embedding once, then re-query
        // with a wider fetch window while filtered survivors are short of the
        // configured top_k. Rounds are bounded by the budget.
        let mut merged: Vec<SearchResult> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut vector_search_ms = 0u64;
        let mut rounds_executed = 0usize;
        let mut last_fetch = 0usize;
        for round in 0..budget.max_rounds() {
            let fetch_k = budget.fetch_for_round(round);
            if fetch_k <= last_fetch {
                break;
            }
            last_fetch = fetch_k;
            rounds_executed += 1;

            let round_started = Instant::now();
            let raw = match self
                .dense_retrieval
                .search(
                    query_embedding.clone(),
                    fetch_k,
                    vector_config.similarity_threshold,
                    Some(vector_config.hnsw_ef as usize),
                    filter.clone(),
                    fetch_amplify,
                )
                .await
            {
                Ok(raw) => raw,
                Err(error) => {
                    vector_search_ms += round_started.elapsed().as_millis() as u64;
                    return DenseRetrievalOutcome {
                        results: Err(error),
                        embedding_ms,
                        embedding_provider_ms: embedding_timing.provider_ms,
                        embedding_first_ms: embedding_timing.first_call_ms,
                        embedding_overhead_ms: embedding_timing.overhead_ms,
                        embedding_cache_hits: u64::from(embedding_timing.cache_hit),
                        vector_search_ms,
                        recall_rounds: rounds_executed,
                    };
                }
            };
            vector_search_ms += round_started.elapsed().as_millis() as u64;
            if raw.is_empty() {
                break;
            }
            let filtered = GlobFilter::new()
                .apply(raw, &options.include_patterns, &options.exclude_patterns)
                .unwrap_or_default();
            merge_unique(&mut merged, &mut seen, filtered);
            if merged.len() >= vector_config.top_k {
                break;
            }
        }
        merged.truncate(vector_config.top_k);
        if query_truncated {
            for result in &mut merged {
                result
                    .metadata
                    .insert("query_truncated".to_string(), "true".to_string());
            }
        }
        DenseRetrievalOutcome {
            results: Ok(merged),
            embedding_ms,
            embedding_provider_ms: embedding_timing.provider_ms,
            embedding_first_ms: embedding_timing.first_call_ms,
            embedding_overhead_ms: embedding_timing.overhead_ms,
            embedding_cache_hits: u64::from(embedding_timing.cache_hit),
            vector_search_ms,
            recall_rounds: rounds_executed,
        }
    }
}

/// Append a filtered batch to the accumulator, keeping the first occurrence
/// of each result id. Earlier rounds carry higher scores, so their order wins.
fn merge_unique(
    accumulated: &mut Vec<SearchResult>,
    seen: &mut HashSet<String>,
    batch: Vec<SearchResult>,
) {
    for item in batch {
        if seen.insert(item.id.clone()) {
            accumulated.push(item);
        }
    }
}

/// Shorten a query that the embedder rejected as over its single-item
/// token limit: cut at the estimator's split point for the content
/// share of the reported limit (the remainder is template overhead).
/// Non-token-limit errors and unshortenable queries yield `None`.
fn truncate_over_limit_query(
    embedder: &crate::query::cached_embedder::CachedEmbedder<
        cce_llm_client::OpenAICompatibleProvider,
    >,
    query: &str,
    error: &cce_llm::LlmError,
) -> Option<String> {
    let cce_llm::LlmError::TokenLimitExceeded(_, limit) = error else {
        return None;
    };
    let estimator = embedder.token_estimator();
    let content_limit = limit
        .saturating_sub(embedder.template_overhead_tokens())
        .max(1);
    let split = estimator.find_split_point(query, content_limit);
    if split == 0 || split >= query.len() {
        return None;
    }
    Some(query[..split].to_string())
}

fn build_search_filter(options: &QueryOptions, group_id: &str) -> SearchFilter {
    SearchFilter {
        epochs: Vec::new(),
        excluded_files: None,
        group_id: Some(group_id.to_string()),
        point_type: Some(PointKind::Chunk),
        file_path: None,
        directory_prefix: options.directory_prefix.clone(),
        exclude_test: options
            .exclude_content_types
            .contains(&crate::query::types::ExcludableContentType::Test),
        exclude_generated: options
            .exclude_content_types
            .contains(&crate::query::types::ExcludableContentType::Generated),
        exclude_dependency: options
            .exclude_content_types
            .contains(&crate::query::types::ExcludableContentType::Dependency),
        include_categories: if options.include_categories.is_empty() {
            None
        } else {
            Some(options.include_categories.clone())
        },
        exclude_categories: if options.exclude_categories.is_empty() {
            None
        } else {
            Some(options.exclude_categories.clone())
        },
        raw_filter: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn hit(id: &str, score: f32) -> SearchResult {
        SearchResult {
            id: id.to_string(),
            score,
            original_score: score,
            vector_score: score,
            metadata: HashMap::new(),
            ..Default::default()
        }
    }

    #[test]
    fn merge_unique_keeps_first_occurrence_and_order() {
        let mut accumulated = Vec::new();
        let mut seen = HashSet::new();
        merge_unique(
            &mut accumulated,
            &mut seen,
            vec![hit("a", 0.9), hit("b", 0.8)],
        );
        // Second round repeats "a" with a higher score and adds "c".
        merge_unique(
            &mut accumulated,
            &mut seen,
            vec![hit("a", 1.0), hit("c", 0.7)],
        );
        assert_eq!(
            accumulated
                .iter()
                .map(|r| r.id.as_str())
                .collect::<Vec<_>>(),
            vec!["a", "b", "c"]
        );
        // First-round score for "a" wins (earlier rounds rank higher).
        assert_eq!(accumulated[0].score, 0.9);
    }

    #[test]
    fn merge_unique_on_empty_batch_is_noop() {
        let mut accumulated = vec![hit("a", 0.9)];
        let mut seen: HashSet<String> = ["a".to_string()].into_iter().collect();
        merge_unique(&mut accumulated, &mut seen, vec![]);
        assert_eq!(accumulated.len(), 1);
    }
}
