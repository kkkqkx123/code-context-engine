//! BM25 retrieval strategy
//!
//! Pure BM25 keyword-based recall without vector search dependency.
//! Executes tantivy BM25 search and maps results to the unified SearchResult type.
//!
//! This strategy is suitable for:
//! - Precise combined keyword queries
//! - Environments without embedder/vector DB
//! - BM25-only search mode
//!
//! # Project Isolation
//!
//! BM25 uses native project_id field filtering for multi-tenant isolation.
//! This eliminates dependency on external SQLite queries for project scoping,
//! improving query performance by reducing round-trips to external databases.

use std::collections::HashMap;

use crate::index::vector_store::FulltextStore;
use crate::query::error::{QueryError, Result};
use crate::query::filter::QueryFilter;
use crate::query::retrieval::primitives::RecallBudget;
use crate::query::types::{QueryOptions, SearchResult};
use cce_storage_common::{FulltextSearchOptions, FulltextStorage};

/// BM25 retrieval strategy — pure keyword-based recall with native project isolation
///
/// Performs native project isolation using the project_id field stored in the BM25 index.
/// This eliminates the need for external SQLite verification and improves query performance.
///
/// The strategy calls the fulltext contract on the backend enum, so the
/// local and remote branches share one read path.
#[derive(Clone)]
pub struct Bm25Strategy {
    fulltext: FulltextStore,
}

impl Bm25Strategy {
    pub fn new(fulltext: FulltextStore) -> Self {
        Self { fulltext }
    }

    /// Create BM25 strategy (alias for new)
    pub fn with_client(fulltext: FulltextStore) -> Self {
        Self::new(fulltext)
    }

    /// Execute BM25 keyword retrieval with native project isolation
    ///
    /// Returns raw search results with fields populated from BM25 index.
    /// Unlike vector retrieval, BM25 results include content directly,
    /// so start_line/end_line are not available unless enriched by SQLite.
    ///
    /// Project isolation is performed natively in the BM25 index using the
    /// project_id field, eliminating dependency on SQLite for query filtering.
    /// This improves performance by reducing external lookups.
    pub async fn retrieve(
        &self,
        options: &QueryOptions,
        query_filter: &QueryFilter,
    ) -> Result<Vec<SearchResult>> {
        // Project and epoch isolation are native index filters. Content-type
        // exclusions are indexed markers pushed to storage. Only glob patterns
        // and the prefix field absent from the BM25 index are applied locally
        // with an adaptive refill so filtered slots are filled before fusion.
        let base_limit = options.config.vector.top_k.max(options.config.result.limit);
        let has_post_filter = !options.include_patterns.is_empty()
            || !options.exclude_patterns.is_empty()
            || options.directory_prefix.is_some();
        let budget = RecallBudget::new(base_limit, has_post_filter, &options.config.recall);

        let mut merged: Vec<SearchResult> = Vec::new();
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut last_fetch = 0usize;
        for round in 0..budget.max_rounds() {
            let fetch_limit = budget.fetch_for_round(round);
            if fetch_limit <= last_fetch {
                break;
            }
            last_fetch = fetch_limit;

            let retrieval_options = FulltextSearchOptions {
                limit: fetch_limit,
                offset: 0,
                field_weights: options.config.bm25.field_weights.clone(),
                project_id: options.project_id,
                epochs: query_filter.epochs(),
                excluded_files: if query_filter.excluded_files().is_empty() {
                    None
                } else {
                    Some(query_filter.excluded_files().to_vec())
                },
                exclude_test: options
                    .exclude_content_types
                    .contains(&crate::query::types::ExcludableContentType::Test),
                exclude_generated: options
                    .exclude_content_types
                    .contains(&crate::query::types::ExcludableContentType::Generated),
                exclude_dependency: options
                    .exclude_content_types
                    .contains(&crate::query::types::ExcludableContentType::Dependency),
                include_categories: options.include_categories.clone(),
                exclude_categories: options.exclude_categories.clone(),
                term_operator: options.config.bm25.term_operator,
            };

            let bm25_results = self
                .fulltext
                .search(&options.query, &retrieval_options)
                .await
                .map_err(classify_bm25_error)?;
            if bm25_results.is_empty() {
                break;
            }

            let search_results = map_bm25_results(bm25_results);
            let kept = apply_bm25_strategy_filters(search_results, options, base_limit);
            for item in kept {
                if seen.insert(item.id.clone()) {
                    merged.push(item);
                }
            }
            if merged.len() >= base_limit {
                break;
            }
        }
        merged.truncate(base_limit);
        Ok(merged)
    }
}

/// Map raw fulltext hits to the unified SearchResult.
fn map_bm25_results(bm25_results: Vec<cce_storage_common::FulltextHit>) -> Vec<SearchResult> {
    bm25_results
        .into_iter()
        .map(|r| {
            let chunk_id = r
                .fields
                .get("chunk_id")
                .cloned()
                .unwrap_or_else(|| r.document_id.clone());
            let file_path = r.fields.get("file_path").cloned().unwrap_or_default();
            let title = r.fields.get("title").cloned().unwrap_or_default();
            let entity_ids: Vec<cce_types::EntityId> = r
                .fields
                .get("entity_id")
                .map(|s| cce_types::ChunkEntityRefs::parse_bm25_csv(s))
                .unwrap_or_default();
            // content is an index-only BM25 field (not stored); it is
            // enriched from SQLite by the post-processing pipeline.
            let content = String::new();
            let bm25_score = r.score;

            SearchResult {
                id: chunk_id,
                entity_ids,
                segment_id: r.fields.get("segment_id").cloned(),
                kind: String::new(),
                name: title,
                file_path,
                score: r.score,
                original_score: r.score,
                vector_score: 0.0,
                bm25_score: Some(bm25_score),
                sources: vec!["bm25".to_string()],
                contributing_sub_queries: 0,
                content,
                start_line: 0,
                end_line: 0,
                is_boosted: false,
                boost_reason: None,
                metadata: HashMap::new(),
                pattern_info: None,
                category: None,
                truncated: false,
                content_state: crate::query::types::ContentState::Full,
                secondary_evidence: None,
                entity_scores: Vec::new(),
            }
        })
        .collect()
}

fn apply_bm25_strategy_filters(
    results: Vec<SearchResult>,
    options: &QueryOptions,
    limit: usize,
) -> Vec<SearchResult> {
    use crate::query::retrieval::primitives::GlobFilter;
    // Recall-side cost valve in the raw term-weight domain: candidates
    // below the floor never reach fusion. Disabled at the default 0.0.
    let floor = options.config.bm25.term_weight_threshold;
    let filtered = GlobFilter::new()
        .apply(
            results,
            &options.include_patterns,
            &options.exclude_patterns,
        )
        .unwrap_or_default();
    let mut kept = Vec::with_capacity(filtered.len().min(limit));
    for item in filtered {
        if floor > 0.0 && item.score < floor {
            continue;
        }
        if !directory_prefix_allows(&item.file_path, options.directory_prefix.as_deref()) {
            continue;
        }
        kept.push(item);
        if kept.len() >= limit {
            break;
        }
    }
    kept
}

/// Whether a result path passes the optional directory prefix filter.
///
/// Mirrors the vector storage prefix semantics: exact match or slash-boundary
/// prefix on the normalized project path. The BM25 index carries no prefix
/// field, so this stays a query-time check with over-fetch refill.
fn directory_prefix_allows(file_path: &str, prefix: Option<&str>) -> bool {
    let Some(prefix) = prefix else {
        return true;
    };
    let normalized = cce_types::normalize_project_path(file_path);
    let trimmed = cce_types::normalize_project_path(prefix.trim_matches('/'));
    let trimmed = trimmed.trim_end_matches('/');
    if trimmed.is_empty() {
        return true;
    }
    normalized == trimmed || normalized.starts_with(&format!("{trimmed}/"))
}

/// Classify a BM25 retrieval error.
///
/// Only genuine configuration problems stay `Config`; runtime failures
/// (I/O, corrupted segments, schema/document errors) are transient and become
/// retryable so the query can be reprocessed once the service recovers.
fn classify_bm25_error(error: cce_storage_bm25::Bm25Error) -> QueryError {
    use cce_types::error::common::ErrorClassify;
    if error.is_permanent() {
        QueryError::config(&format!("BM25 search failed: {error}"))
    } else {
        QueryError::retryable("bm25", format!("BM25 search failed: {error}"))
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn test_parse_comma_separated_entity_ids() {
        // The parsing logic is delegated to the shared chunk-entity codec
        let parse_fn =
            |s: &str| -> Vec<cce_types::EntityId> { cce_types::ChunkEntityRefs::parse_bm25_csv(s) };

        // Multiple entity_ids
        let ids = parse_fn("100,200,300");
        assert_eq!(ids.len(), 3);
        assert_eq!(ids[0], cce_types::EntityId(100));
        assert_eq!(ids[1], cce_types::EntityId(200));
        assert_eq!(ids[2], cce_types::EntityId(300));

        // Single entity_id (backward compatible with old index)
        let ids = parse_fn("42");
        assert_eq!(ids.len(), 1);
        assert_eq!(ids[0], cce_types::EntityId(42));

        // Empty string
        let ids = parse_fn("");
        assert!(ids.is_empty());

        // Whitespace handling
        let ids = parse_fn(" 10 , 20 , 30 ");
        assert_eq!(ids.len(), 3);
    }

    #[test]
    fn test_classify_bm25_error_config_variants() {
        use super::classify_bm25_error;
        use crate::query::error::QueryError;
        use cce_storage_bm25::Bm25Error;
        use cce_types::error::common::ErrorClassify;

        let config_error = classify_bm25_error(Bm25Error::Disabled);
        assert!(matches!(config_error, QueryError::Config(_)));
        assert!(!config_error.is_retryable());
        assert!(config_error.is_config_error());
    }

    #[test]
    fn test_classify_bm25_error_runtime_variants() {
        use super::classify_bm25_error;
        use crate::query::error::QueryError;
        use cce_storage_bm25::Bm25Error;
        use cce_types::error::common::ErrorClassify;

        let runtime_error = classify_bm25_error(Bm25Error::Search("reader unavailable".into()));
        match &runtime_error {
            QueryError::Retryable { service, message } => {
                assert_eq!(service, "bm25");
                assert!(message.contains("BM25 search failed"));
            }
            other => panic!("expected retryable error, got {:?}", other),
        }
        assert!(runtime_error.is_retryable());
        assert!(!runtime_error.is_config_error());
    }
}
