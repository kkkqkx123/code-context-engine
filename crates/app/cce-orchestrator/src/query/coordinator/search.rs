//! Entity and single search.

use std::time::Instant;

use cce_types::error::common::ErrorClassify;

use super::super::error::{QueryError, Result};
use super::super::types::{QueryOptions, QueryResult};
use crate::index::vector_store::MetadataStore;
use crate::query::coordinator::QueryCoordinator;

impl QueryCoordinator {
    /// Search entities through the shared substring-token contract.
    ///
    /// Ideal for symbol lookup, autocomplete, and finding entities by partial
    /// names. The query is space-separated substring terms ANDed across
    /// `name`, `signature` and `scoped_name`; at most 8 terms are used.
    /// FTS5-only syntax (prefix `auth*`, phrases, boolean operators, field
    /// qualifiers) is a local-backend enhancement and is not portable here.
    /// Result order is backend-defined and not part of the contract.
    ///
    /// # Arguments
    ///
    /// * `query` - space-separated substring terms (portable syntax)
    /// * `project_id` - Project ID to search within
    /// * `limit` - Maximum number of results to return
    ///
    /// # Returns
    ///
    /// Vector of entity records matching the search query, backend-defined order.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let entities = coordinator.search_entities("auth login", 20, &[])?;
    /// ```
    pub async fn search_entities(
        &self,
        query: &str,
        limit: i64,
        kinds: &[String],
    ) -> Result<Vec<cce_storage_common::metadb::EntityRecord>> {
        let store = self
            .metadata_store
            .as_ref()
            .ok_or_else(|| QueryError::Config("FTS5 entity search not configured".to_string()))?;

        let view = self.searcher.load_query_filter(self.project_id).await?;

        let start = Instant::now();
        let result =
            Self::search_entities_at_view(store, query, self.project_id, limit, &view, kinds).await;
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;

        // Record metrics for FTS5 search (using QueryMetrics)
        if let Some(metrics) = &self.metrics {
            let count = result.as_ref().map_or(0, |r| r.len());
            // For FTS5 search, always treat as cache miss since it's a direct DB query
            metrics.record_query(elapsed, false, count);
        }

        result.map_err(|e| QueryError::InvalidQuery(format!("FTS5 search failed: {e}")))
    }

    /// Entity search over the full epoch view through the relation contract.
    ///
    /// Two-stage resolution ("own first, miss → parent"): an empty
    /// own-generation result falls back to the inherited parent epoch.
    /// Excluded-file filtering runs inside the branch so only the visible
    /// view is returned.
    pub(crate) async fn search_entities_at_view(
        store: &MetadataStore,
        query: &str,
        project_id: i64,
        limit: i64,
        view: &crate::query::filter::QueryFilter,
        kinds: &[String],
    ) -> std::result::Result<Vec<cce_storage_common::metadb::EntityRecord>, cce_types::StorageError>
    {
        use cce_storage_common::MetadataStorage;

        let entities = store
            .entities_search_fts(project_id, query, limit, view.epoch_value(), &[], kinds)
            .await?;
        if !entities.is_empty() {
            return Ok(entities);
        }
        let Some(parent_epoch) = view.parent_epoch() else {
            return Ok(Vec::new());
        };
        store
            .entities_search_fts(
                project_id,
                query,
                limit,
                parent_epoch,
                view.excluded_files(),
                kinds,
            )
            .await
    }

    /// Check if entity search is available (relation store attached)
    pub fn has_fts5_search(&self) -> bool {
        self.metadata_store.is_some()
    }

    // ========== Unified Search ==========

    /// Execute search with given options
    ///
    /// Supports all search strategies based on SearchSources:
    /// - VectorOnly: Pure vector semantic search (BM25 for consensus boost only)
    /// - HybridFusion: Dense + BM25 hybrid search with application-level fusion
    ///
    /// # Fault Tolerance
    ///
    /// If a retryable error occurs (service unavailable), the query is
    /// automatically preserved in the retry queue for later reprocessing
    /// when the service recovers. The error is still propagated to the
    /// caller so the degradation is visible.
    pub async fn search(&self, options: &QueryOptions) -> Result<QueryResult> {
        let filter_started = Instant::now();
        let view = self.searcher.load_query_filter(options.project_id).await?;
        let filter_ms = filter_started.elapsed().as_millis() as u64;
        let mut result = self.search_with_view(options, &view).await?;
        result.stages.filter_ms = filter_ms;
        Ok(result)
    }

    /// Execute a search against a pre-resolved epoch view, sharing it with
    /// the searcher so one request reads the active manifest only once.
    pub(crate) async fn search_with_view(
        &self,
        options: &QueryOptions,
        view: &crate::query::filter::QueryFilter,
    ) -> Result<QueryResult> {
        self.search_with_view_inner(options, view, true).await
    }

    /// Execute one sub-query of an aggregated request.
    ///
    /// Identical to [`Self::search_with_view`] except that a retryable failure
    /// is not queued for reprocessing: a sub-query is only meaningful as part
    /// of its merge, so replaying it alone would warm a result the caller never
    /// asked for and multiply one aggregated failure into N queued retries.
    /// The aggregated request as a whole is not retried either — its partial
    /// output is a valid answer.
    pub(crate) async fn search_sub_query_with_view(
        &self,
        options: &QueryOptions,
        view: &crate::query::filter::QueryFilter,
    ) -> Result<QueryResult> {
        self.search_with_view_inner(options, view, false).await
    }

    pub(crate) async fn search_with_view_inner(
        &self,
        options: &QueryOptions,
        view: &crate::query::filter::QueryFilter,
        enqueue_retry: bool,
    ) -> Result<QueryResult> {
        let start = std::time::Instant::now();

        // Check capabilities before executing
        self.check_capabilities(options)?;

        // Caching and the single-flight guard already live on the searcher:
        // `Searcher::search_with_view` routes through `QueryCache::get_or_compute`
        // keyed by the same `CacheKey` this coordinator would otherwise build.
        // Delegating to it (instead of a separate outer get/put on the same
        // shared cache) removes the redundant double-write and, importantly,
        // avoids re-entering `get_or_compute` for the same key: that method
        // takes a non-reentrant per-key mutex, so a coordinator that called it
        // and then invoked the searcher would deadlock on itself.
        let timeout_ms = options.config.timeout_ms;
        let search_result = match tokio::time::timeout(
            std::time::Duration::from_millis(timeout_ms),
            self.searcher.search_with_view(options, view),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err(QueryError::Timeout { timeout_ms }),
        };

        match search_result {
            Ok(result) => {
                // Record metrics if enabled. The cache-hit flag is carried on
                // the result by the searcher's `get_or_compute`.
                if let Some(metrics) = &self.metrics {
                    let latency_ms = start.elapsed().as_secs_f64() * 1000.0;
                    metrics.record_query(latency_ms, result.from_cache, result.items.len());
                }
                Ok(result)
            }
            Err(e) if e.is_retryable() && enqueue_retry => {
                // Preserve the query progress in the retry queue
                self.retry_queue.push(options.clone()).await;
                let queue_len = self.retry_queue.len().await;
                tracing::warn!(
                    error = %e,
                    queue_len,
                    "Retryable error, query queued for later reprocessing"
                );
                Err(e)
            }
            Err(e) => Err(e),
        }
    }
}
