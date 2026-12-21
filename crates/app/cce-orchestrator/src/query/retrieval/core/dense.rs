//! Dense vector retrieval implementation
//!
//! Provides low-level dense vector search operations.
//! This layer handles direct vector backend interaction and result mapping,
//! separated from high-level orchestration concerns.

use std::collections::HashMap;

use crate::index::vector_store::VectorStore;
use crate::query::error::{QueryError, Result};
use crate::query::types::SearchResult;
use cce_storage_common::{DenseSearchQuery, FetchAmplifyConfig, SearchFilter, VectorStorage};

/// Dense vector retrieval handler
///
/// Provides low-level dense search operations against the vector backend.
/// This is a stateless implementation focused on direct vector search.
#[derive(Clone)]
pub struct DenseRetrieval {
    vector: VectorStore,
}

impl DenseRetrieval {
    /// Create a new dense retrieval instance
    pub fn new(vector: VectorStore) -> Self {
        Self { vector }
    }

    /// Search vectors in the vector backend with pre-computed embedding
    ///
    /// # Arguments
    ///
    /// * `query_embedding` - Pre-computed query embedding vector
    /// * `top_k` - Number of results to return
    /// * `min_score` - Minimum score threshold (0.0 to disable)
    /// * `hnsw_ef` - HNSW search parameter (optional)
    /// * `filter` - Payload filter for result filtering
    /// * `fetch_amplify` - Storage-layer internal scan budget for filtered queries
    ///
    /// # Returns
    ///
    /// Returns the list of search results mapped to SearchResult format
    pub async fn search(
        &self,
        query_embedding: Vec<f32>,
        top_k: usize,
        min_score: f32,
        hnsw_ef: Option<usize>,
        filter: SearchFilter,
        fetch_amplify: FetchAmplifyConfig,
    ) -> Result<Vec<SearchResult>> {
        if !filter.is_business_query() {
            return Err(QueryError::InvalidQuery(
                "raw_filter is a backend-debug escape hatch and is rejected on business query paths"
                    .to_string(),
            ));
        }
        let mut dense_query = DenseSearchQuery::new(query_embedding, top_k);

        if min_score > 0.0 {
            dense_query = dense_query.with_score_threshold(min_score);
        }

        if let Some(ef) = hnsw_ef {
            dense_query = dense_query.with_hnsw_ef(ef as u64);
        }

        dense_query = dense_query.with_filter(filter);
        dense_query = dense_query.with_fetch_amplify(fetch_amplify);

        let results = self.vector.search_dense(dense_query).await.map_err(|e| {
            QueryError::Vector(cce_llm_client::LlmError::Http(
                cce_types::error::common::HttpError::new(e.to_string()),
            ))
        })?;

        let search_results: Vec<SearchResult> = results
            .into_iter()
            .map(|r| SearchResult {
                id: r.id.clone(),
                entity_ids: r
                    .payload
                    .entity_ids
                    .clone()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|&id| id >= 0)
                    .map(|id| cce_types::EntityId(id as u64))
                    .collect(),
                segment_id: r.payload.segment_id.clone(),
                kind: String::new(),
                name: extract_name(&r.id),
                file_path: r.payload.file_path.clone(),
                score: r.score,
                original_score: r.score,
                vector_score: r.score,
                bm25_score: None,
                sources: vec!["vector".to_string()],
                contributing_sub_queries: 0,
                content: String::new(),
                start_line: 0,
                end_line: 0,
                is_boosted: false,
                boost_reason: None,
                metadata: HashMap::new(),
                pattern_info: None,
                category: None,
                truncated: r.payload.truncated.unwrap_or(false),
                content_state: crate::query::types::ContentState::Full,
                secondary_evidence: None,
                entity_scores: Vec::new(),
            })
            .collect();

        Ok(search_results)
    }
}

/// Best-effort name derived from the point id before SQLite enrichment.
///
/// This is a temporary placeholder: `enrich_from_chunk` overwrites `name` with
/// the chunk's `entity_names` whenever the SQLite record is available. Kept so
/// unenriched results (no metadata store) still carry a readable label.
fn extract_name(id: &str) -> String {
    id.split(':').nth(1).unwrap_or(id).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[tokio::test]
    async fn rejects_raw_filter_on_business_path() {
        use cce_config::modules::{DistanceMetric, LocalVectorConfig};
        // Declared before the store so it outlives the memory-mapped engine.
        let dir = tempfile::tempdir().expect("tempdir");
        let store = cce_storage_vector_local::LocalVectorStore::open_at(
            dir.path(),
            &LocalVectorConfig {
                data_dir: None,
                vector_size: 4,
                distance_metric: DistanceMetric::Cosine,
                hnsw_m: None,
                hnsw_ef_construct: None,
                hnsw_ef_search: None,
                full_scan_threshold: None,
            },
        )
        .expect("open store");
        let retrieval = DenseRetrieval::new(VectorStore::Local(Arc::new(store)));
        let filter = SearchFilter {
            raw_filter: Some(serde_json::json!({"term": {"group_id": "g"}})),
            ..Default::default()
        };
        let err = retrieval
            .search(
                vec![1.0, 0.0, 0.0, 0.0],
                5,
                0.0,
                None,
                filter,
                FetchAmplifyConfig::default(),
            )
            .await
            .expect_err("raw_filter must be rejected");
        assert!(
            matches!(err, QueryError::InvalidQuery(_)),
            "unexpected error: {err}"
        );
    }
}
