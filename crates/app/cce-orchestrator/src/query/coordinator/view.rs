//! Coordinator view helpers.

use super::core::*;
use std::sync::Arc;

use cce_codegraph::CallChainQuery;
use cce_config::project_registry::ProjectScope;
use cce_metrics::QueryMetrics;

use super::super::cache::QueryCache;
use super::super::capabilities::IndexCapabilities;
use super::super::relation_searcher::RelationSearcher;
use super::super::retry_queue::RetryQueue;
use crate::index::vector_store::FulltextStore;
use crate::index::vector_store::MetadataStore;
use crate::index::vector_store::VectorStore;
use crate::query::coordinator::QueryCoordinator;

impl QueryCoordinator {
    /// Create a new builder for QueryCoordinator with required components
    pub fn builder(
        vector: VectorStore,
        embedder: Arc<cce_llm_client::OpenAICompatibleProvider>,
        fulltext: FulltextStore,
        call_chain_query: Arc<CallChainQuery>,
        scope: ProjectScope,
    ) -> QueryCoordinatorBuilder {
        QueryCoordinatorBuilder::new(vector, embedder, fulltext, call_chain_query, scope)
    }

    /// Set monitoring metrics
    pub fn with_metrics(mut self, metrics: Arc<QueryMetrics>) -> Self {
        self.metrics = Some(metrics);
        self
    }

    /// Get a reference to the metrics (if enabled)
    pub fn metrics(&self) -> Option<&Arc<QueryMetrics>> {
        self.metrics.as_ref()
    }

    /// Replace the query cache with a shared instance.
    ///
    /// `QueryCache` clones share the underlying store, so handing every
    /// per-request coordinator the same clone makes them populate one cache
    /// instead of one throwaway cache each. A per-request cache always
    /// starts empty, so identical concurrent queries each re-run embedding
    /// and all queue behind the shared LLM rate limiter.
    pub fn with_shared_cache(mut self, cache: QueryCache) -> Self {
        self.cache = cache;
        self
    }

    /// Replace the retry queue with a shared instance.
    ///
    /// Coordinators are built per request, so the default queue is
    /// throwaway and retryable failures would be lost with it. Sharing the
    /// engine-owned per-project queue keeps single and aggregated queries
    /// on one retry path with the background retry processor.
    pub fn with_retry_queue(mut self, queue: Arc<RetryQueue>) -> Self {
        self.retry_queue = queue;
        self
    }

    /// Attach the relation backend for FTS5 entity search via enum dispatch.
    pub fn with_metadata_store(mut self, store: MetadataStore) -> Self {
        self.metadata_store = Some(store);
        self
    }

    /// Get a reference to the relation searcher
    pub fn relation_searcher(&self) -> &RelationSearcher {
        &self.relation_searcher
    }

    /// Clone the relation searcher handle for graph queries.
    pub fn relation_searcher_arc(&self) -> Arc<RelationSearcher> {
        Arc::clone(&self.relation_searcher)
    }

    /// Get index capabilities
    pub fn capabilities(&self) -> IndexCapabilities {
        self.capabilities
    }

    /// Check if a specific index is available
    pub fn has_capability(&self, index: &str) -> bool {
        match index {
            "vector" | "vectors" => self.capabilities.has_vectors(),
            "bm25" => self.capabilities.has_bm25(),
            "relation" | "relations" => self.capabilities.has_relations(),
            _ => false,
        }
    }

    // ========== Entity Search (FTS5) ==========
}
