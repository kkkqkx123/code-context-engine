//! Retry queue handling.

use std::sync::Arc;

use cce_types::error::common::ErrorClassify;

use super::super::retry_queue::RetryQueue;
use crate::query::coordinator::QueryCoordinator;

impl QueryCoordinator {
    /// Get a reference to the retry queue
    pub fn retry_queue(&self) -> &Arc<RetryQueue> {
        &self.retry_queue
    }

    /// Process queued queries that are ready for retry
    ///
    /// Called when the circuit breaker transitions to half-open or when
    /// an external signal indicates services may have recovered.
    ///
    /// Returns the number of queries that were re-attempted.
    pub async fn process_retry_queue(&self) -> usize {
        let pending = self.retry_queue.drain_ready().await;
        if pending.is_empty() {
            return 0;
        }

        let count = pending.len();
        tracing::trace!(count, "Processing retry queue");

        for options in pending {
            let view = match self.searcher.load_query_filter(options.project_id).await {
                Ok(view) => view,
                Err(error) => {
                    tracing::warn!(%error, "Failed to resolve retry query epoch");
                    self.retry_queue.push(options).await;
                    continue;
                }
            };
            match self.searcher.search_with_view(&options, &view).await {
                Ok(result) => {
                    // Warm the searcher-owned cache: it owns the read path,
                    // so the entry is visible however the coordinator was
                    // assembled, even when the coordinator handle is private.
                    self.searcher
                        .cache_handle()
                        .put_result_for_view(&options, &view, result)
                        .await;
                    tracing::trace!(
                        query = %options.query,
                        "Retry queue query succeeded"
                    );
                }
                Err(e) if e.is_retryable() => {
                    // Re-queue for next retry cycle
                    self.retry_queue.push(options).await;
                    tracing::warn!(
                        error = %e,
                        "Retry queue query failed again, re-queued"
                    );
                }
                Err(e) => {
                    tracing::error!(
                        error = %e,
                        "Retry queue query failed with non-retryable error, discarding"
                    );
                }
            }
        }

        count
    }

    /// Execute aggregated search with multiple sub-queries
    ///
    /// Max concurrently executing sub-queries in an aggregated search. Each
    /// sub-query runs the full search pipeline, so unbounded concurrency would
    /// multiply the load on Qdrant / the embedder by the sub-query count.
    pub(crate) const AGGREGATED_SUB_QUERY_CONCURRENCY: usize = 4;

    /// Upper bound for one sub-query limit after inflation. Keeps the merged
    /// recall cost predictable when many sub-queries run at once.
    pub(crate) const MAX_SUBQUERY_LIMIT: usize = 100;
}
