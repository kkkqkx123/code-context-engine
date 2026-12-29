//! Coordinator struct and builder.

use std::sync::Arc;

use cce_codegraph::CallChainQuery;
use cce_config::project_registry::ProjectScope;
use cce_llm_client::ProductionRerankHandler;
use cce_metrics::{MetricsRegistry, QueryMetrics, SearchMetrics};

use super::super::SearcherBuilder;
use super::super::cache::{CacheConfig, QueryCache};
use super::super::capabilities::IndexCapabilities;
use super::super::relation_searcher::RelationSearcher;
use super::super::retry_queue::RetryQueue;
use super::super::searcher::Searcher;
use crate::index::vector_store::FulltextStore;
use crate::index::vector_store::MetadataStore;
use crate::index::vector_store::VectorStore;

/// Query coordinator facade over the search and relation searchers.
#[derive(Clone)]
pub struct QueryCoordinator {
    /// Unified searcher for vector/BM25 searches
    pub(crate) searcher: Arc<Searcher>,
    /// Relation searcher for call chain queries
    pub(crate) relation_searcher: Arc<RelationSearcher>,
    /// Query cache
    pub(crate) cache: QueryCache,
    /// Index capabilities
    pub(crate) capabilities: IndexCapabilities,
    /// Relation backend for FTS5 entity search (optional, local branch only)
    pub(crate) metadata_store: Option<MetadataStore>,
    /// Monitoring metrics (optional)
    pub(crate) metrics: Option<Arc<QueryMetrics>>,
    /// Retry queue for preserving query progress during service outages
    pub(crate) retry_queue: Arc<RetryQueue>,
    /// Bound project ID — all queries are scoped to this project
    pub(crate) project_id: i64,
}

/// Builder for QueryCoordinator that eliminates the need for multiple factory methods
/// and resolves clippy's too_many_arguments warning.
#[derive(Default)]
pub struct QueryCoordinatorBuilder {
    pub(crate) searcher_builder: Option<SearcherBuilder>,
    pub(crate) relation_searcher: Option<Arc<RelationSearcher>>,
    pub(crate) cache_config: Option<CacheConfig>,
    pub(crate) shared_cache: Option<QueryCache>,
    pub(crate) capabilities: Option<IndexCapabilities>,
    pub(crate) metadata_store: Option<MetadataStore>,
    pub(crate) metrics_registry: Option<Arc<MetricsRegistry>>,
    pub(crate) retry_queue: Option<Arc<RetryQueue>>,
    pub(crate) project_id: i64,
}

impl QueryCoordinatorBuilder {
    /// Create a new builder with required components
    pub(crate) fn new(
        vector: VectorStore,
        embedder: Arc<cce_llm_client::OpenAICompatibleProvider>,
        fulltext: FulltextStore,
        call_chain_query: Arc<CallChainQuery>,
        scope: ProjectScope,
    ) -> Self {
        let project_id = scope.project_id();
        let searcher_builder = Searcher::builder(vector, embedder, fulltext, scope);
        let relation_searcher = Arc::new(RelationSearcher::new(call_chain_query));

        Self {
            searcher_builder: Some(searcher_builder),
            relation_searcher: Some(relation_searcher),
            cache_config: None,
            shared_cache: None,
            capabilities: None,
            metadata_store: None,
            metrics_registry: None,
            retry_queue: None,
            project_id,
        }
    }

    /// Attach the relation backend via enum dispatch.
    ///
    /// Reads go through the relation contract; the handle is also forwarded
    /// to the searcher through the backend enum.
    pub fn with_metadata_store(mut self, store: MetadataStore) -> Self {
        self.metadata_store = Some(store.clone());
        if let Some(builder) = self.searcher_builder.take() {
            self.searcher_builder = Some(builder.with_metadata_store(store));
        }
        self
    }

    /// Enable the generative LLM rerank handler
    pub fn with_rerank(mut self, rerank_handler: Arc<ProductionRerankHandler>) -> Self {
        if let Some(builder) = self.searcher_builder.take() {
            self.searcher_builder = Some(builder.with_rerank(rerank_handler));
        }
        self
    }

    /// Enable plugin-based reranking (forwarded to the searcher).
    pub fn with_plugin_rerank(
        mut self,
        plugins: Vec<std::sync::Arc<dyn cce_plugin::CodePlugin>>,
    ) -> Self {
        if let Some(builder) = self.searcher_builder.take() {
            self.searcher_builder = Some(builder.with_plugin_rerank(plugins));
        }
        self
    }

    /// Attach the chat-derived annotation estimator (forwarded).
    pub fn with_annotation_token_estimator(
        mut self,
        estimator: std::sync::Arc<cce_utils::token_estimation::TokenEstimator>,
    ) -> Self {
        if let Some(builder) = self.searcher_builder.take() {
            self.searcher_builder = Some(builder.with_annotation_token_estimator(estimator));
        }
        self
    }

    /// Attach the plugin registry for query-side capabilities (forwarded).
    pub fn with_plugin_registry(mut self, registry: Arc<cce_plugin::PluginRegistry>) -> Self {
        if let Some(builder) = self.searcher_builder.take() {
            self.searcher_builder = Some(builder.with_plugin_registry(registry));
        }
        self
    }

    /// Attach one shared query result cache to the searcher and the
    /// coordinator. Single-query and aggregated keys never collide, so both
    /// layers can use the same single-flight store.
    pub fn with_shared_cache(mut self, cache: QueryCache) -> Self {
        self.shared_cache = Some(cache.clone());
        if let Some(builder) = self.searcher_builder.take() {
            self.searcher_builder = Some(builder.with_shared_cache(cache));
        }
        self
    }

    /// Override the relation searcher (e.g. snapshot-backed).
    pub fn with_relation_searcher(mut self, searcher: Arc<RelationSearcher>) -> Self {
        self.relation_searcher = Some(searcher);
        self
    }

    /// Attach the engine-owned retry queue instead of a throwaway one.
    pub fn with_retry_queue(mut self, queue: Arc<RetryQueue>) -> Self {
        self.retry_queue = Some(queue);
        self
    }

    /// Enable search metrics collection
    pub fn with_metrics_registry(mut self, registry: Arc<MetricsRegistry>) -> Self {
        self.metrics_registry = Some(registry.clone());
        if let Some(builder) = self.searcher_builder.take() {
            self.searcher_builder =
                Some(builder.with_search_metrics(SearchMetrics::new(&registry, self.project_id)));
        }
        self
    }

    /// Configure the per-searcher query embedding cache (forwarded).
    pub fn with_embedding_cache_config(
        mut self,
        max_entries: u64,
        max_bytes: u64,
        ttl: std::time::Duration,
    ) -> Self {
        if let Some(builder) = self.searcher_builder.take() {
            self.searcher_builder =
                Some(builder.with_embedding_cache_config(max_entries, max_bytes, ttl));
        }
        self
    }

    /// Configure query cache
    pub fn with_cache_config(mut self, cache_config: CacheConfig) -> Self {
        self.cache_config = Some(cache_config);
        self
    }

    /// Configure index capabilities
    pub fn with_capabilities(mut self, capabilities: IndexCapabilities) -> Self {
        self.capabilities = Some(capabilities);
        self
    }

    /// Build the final QueryCoordinator
    pub fn build(self) -> QueryCoordinator {
        let searcher = self
            .searcher_builder
            .expect("searcher_builder must be set")
            .build();
        let relation_searcher = self
            .relation_searcher
            .expect("relation_searcher must be set");

        let cache = self
            .shared_cache
            .unwrap_or_else(|| QueryCache::new(self.cache_config.unwrap_or_default()));

        QueryCoordinator {
            searcher: Arc::new(searcher),
            relation_searcher,
            cache,
            capabilities: self.capabilities.unwrap_or_default(),
            metadata_store: self.metadata_store,
            metrics: None,
            retry_queue: self
                .retry_queue
                .unwrap_or_else(|| Arc::new(RetryQueue::new())),
            project_id: self.project_id,
        }
    }
}
