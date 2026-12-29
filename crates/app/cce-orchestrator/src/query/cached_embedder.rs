//! Query-side embedding memoization.
//!
//! A single search flow can require embedding the same query text more than
//! once: each recall path calls `Embedder::embed_one` with the identical
//! text. This wrapper shares one remote call across all
//! consumers of a project's [`Searcher`](super::Searcher) by caching results
//! per query text; concurrent identical lookups additionally coalesce into a
//! single in-flight remote call (single-flight).
//!
//! The embedder instance is fixed for the searcher's lifetime (the server
//! rebuilds searchers when the configuration changes), so the query text is
//! a sufficient cache key. Batch methods are delegated uncached: the query
//! path only uses `embed_one`.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use cce_llm::{EmbeddingProvider, EmbeddingResult, EmbeddingTiming, LlmError};
use moka::future::Cache;

/// Maximum number of cached query embeddings per searcher.
const CACHE_MAX_ENTRIES: u64 = 512;

/// Maximum accounted bytes of cached query embeddings per searcher.
const CACHE_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// Time-to-live for one cached query embedding.
const CACHE_TTL: Duration = Duration::from_secs(600);

/// Wrapper that deduplicates `embed_one` calls per query text.
pub struct CachedEmbedder<E = cce_llm_client::OpenAICompatibleProvider> {
    inner: Arc<E>,
    cache: Cache<String, Vec<f32>>,
    last_timing: Mutex<EmbeddingTiming>,
}

impl<E: EmbeddingProvider> CachedEmbedder<E> {
    /// Wrap the given embedder with the default TTL cache.
    pub fn new(inner: Arc<E>) -> Self {
        Self::with_config(inner, CACHE_MAX_ENTRIES, CACHE_MAX_BYTES, CACHE_TTL)
    }

    /// Wrap the embedder with explicit entry, byte and TTL capacities.
    /// A zero byte budget keeps the entry limit only. With a byte budget
    /// each entry weighs at least the budget divided by the entry limit,
    /// so the byte cap enforces the entry cap as well.
    pub fn with_config(inner: Arc<E>, max_entries: u64, max_bytes: u64, ttl: Duration) -> Self {
        let builder = Cache::builder().time_to_live(ttl);
        let cache = if max_bytes > 0 {
            let entry_floor: u64 = max_bytes
                .checked_div(max_entries)
                .map_or(1, |per_entry| per_entry.max(1));
            builder
                .weigher(move |key: &String, value: &Vec<f32>| {
                    let accounted = key.len() as u64 + value.len() as u64 * 4 + 64;
                    u32::try_from(accounted.max(entry_floor)).unwrap_or(u32::MAX)
                })
                .max_capacity(max_bytes)
                .build()
        } else {
            builder.max_capacity(max_entries).build()
        };
        Self {
            inner,
            cache,
            last_timing: Mutex::new(EmbeddingTiming::default()),
        }
    }

    /// Wrap with an explicit TTL; test-only, used for expiry testing.
    #[cfg(test)]
    fn with_ttl(inner: Arc<E>, ttl: Duration) -> Self {
        Self::with_config(inner, CACHE_MAX_ENTRIES, CACHE_MAX_BYTES, ttl)
    }
}

impl CachedEmbedder<cce_llm_client::OpenAICompatibleProvider> {
    /// The token estimator the wrapped provider resolved.
    pub fn token_estimator(&self) -> std::sync::Arc<cce_utils::token_estimation::TokenEstimator> {
        self.inner.token_estimator()
    }

    /// Fixed provider-template overhead charged per embedded text.
    pub fn template_overhead_tokens(&self) -> usize {
        self.inner.template_overhead_tokens()
    }
}

impl<E: EmbeddingProvider> CachedEmbedder<E> {
    pub async fn embed(&self, texts: &[&str]) -> Result<EmbeddingResult, LlmError> {
        let owned: Vec<String> = texts.iter().map(|s| (*s).to_string()).collect();
        <E as EmbeddingProvider>::embed(&self.inner, &owned).await
    }

    pub async fn embed_one(&self, text: &str) -> Result<Vec<f32>, LlmError> {
        let key = text.to_owned();
        let invoked = Arc::new(AtomicBool::new(false));
        let inner = Arc::clone(&self.inner);
        let pending = {
            let key = key.clone();
            let invoked = Arc::clone(&invoked);
            async move {
                inner.reset_embedding_timing();
                invoked.store(true, Ordering::Release);
                <E as EmbeddingProvider>::embed_one(&inner, &key).await
            }
        };
        let result = self
            .cache
            .try_get_with(key, pending)
            .await
            .map_err(|err| Arc::try_unwrap(err).unwrap_or_else(|shared| (*shared).clone()));
        let timing = if invoked.load(Ordering::Acquire) {
            self.inner.last_embedding_timing()
        } else {
            EmbeddingTiming {
                cache_hit: true,
                ..EmbeddingTiming::default()
            }
        };
        *self
            .last_timing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = timing;
        result
    }

    pub async fn embed_vectors(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, LlmError> {
        let owned: Vec<String> = texts.iter().map(|s| (*s).to_string()).collect();
        let result = <E as EmbeddingProvider>::embed(&self.inner, &owned).await?;
        Ok(result.embeddings)
    }

    pub fn dimension(&self) -> usize {
        <E as EmbeddingProvider>::dimension(&self.inner)
    }

    pub fn model_name(&self) -> &str {
        <E as EmbeddingProvider>::model_name(&self.inner)
    }

    pub fn is_healthy(&self) -> bool {
        <E as EmbeddingProvider>::is_healthy(&self.inner)
    }
}

impl<E: EmbeddingProvider> EmbeddingProvider for CachedEmbedder<E> {
    async fn embed(&self, texts: &[String]) -> Result<EmbeddingResult, LlmError> {
        let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
        CachedEmbedder::embed(self, &refs).await
    }

    fn dimension(&self) -> usize {
        CachedEmbedder::dimension(self)
    }

    fn model_name(&self) -> &str {
        CachedEmbedder::model_name(self)
    }

    fn is_healthy(&self) -> bool {
        CachedEmbedder::is_healthy(self)
    }

    fn last_embedding_timing(&self) -> EmbeddingTiming {
        *self
            .last_timing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn reset_embedding_timing(&self) {
        self.inner.reset_embedding_timing();
        *self
            .last_timing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = EmbeddingTiming::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use llm_suite_embedding::EmbeddingError;
    use llm_suite_embedding::mock::{MockEmbeddingProvider, MockEmbeddingStep};

    type MockEmbedder = cce_llm_client::OpenAICompatibleProvider<MockEmbeddingProvider>;

    fn create_test_embedder(mock: MockEmbeddingProvider) -> Arc<MockEmbedder> {
        Arc::new(MockEmbedder::from_embed_provider(mock, "test-model", 3))
    }

    #[tokio::test]
    async fn repeated_text_hits_cache_once() {
        let embedder = create_test_embedder(MockEmbeddingProvider::new("test-model", 3));
        let cached = CachedEmbedder::new(Arc::clone(&embedder));

        let first = cached.embed_one("same query").await.expect("first embed");
        let second = cached.embed_one("same query").await.expect("second embed");

        assert_eq!(first, second);
        assert_eq!(
            embedder.inner_provider().recorded_batch_sizes(),
            vec![1],
            "identical text must be embedded exactly once"
        );

        let _ = cached.embed_one("other query").await.expect("other embed");
        assert_eq!(embedder.inner_provider().recorded_batch_sizes(), vec![1, 1]);
    }

    #[tokio::test]
    async fn failed_embed_is_not_cached() {
        let mock = MockEmbeddingProvider::with_steps(vec![MockEmbeddingStep::Fail(
            EmbeddingError::Provider {
                status: 429,
                message: "rate limit exceeded".to_string(),
                retry_after_ms: None,
            },
        )])
        .with_dimension(3);
        let embedder = create_test_embedder(mock);
        let cached = CachedEmbedder::new(Arc::clone(&embedder));

        let err = cached
            .embed_one("flaky query")
            .await
            .expect_err("first call fails");
        assert_eq!(err.error_code(), "LLM_RATE_LIMIT_EXCEEDED_ERROR");

        let first = cached.embed_one("flaky query").await.expect("retry embed");
        let second = cached.embed_one("flaky query").await.expect("cached embed");
        assert_eq!(first, second);

        assert_eq!(
            embedder.inner_provider().recorded_batch_sizes(),
            vec![1, 1],
            "failure must not be cached; success must be"
        );
    }

    #[tokio::test]
    async fn concurrent_identical_texts_share_one_remote_call() {
        let mock =
            MockEmbeddingProvider::with_steps(vec![MockEmbeddingStep::Delayed { delay_ms: 20 }])
                .with_dimension(3);
        let embedder = create_test_embedder(mock);
        let cached = Arc::new(CachedEmbedder::new(embedder));

        let mut handles = Vec::new();
        for _ in 0..8 {
            let cached = Arc::clone(&cached);
            handles.push(tokio::spawn(async move {
                cached.embed_one("shared query").await.expect("embed")
            }));
        }
        for handle in handles {
            handle.await.expect("task join");
        }

        assert_eq!(
            cached.inner.inner_provider().recorded_batch_sizes(),
            vec![1],
            "concurrent identical texts must coalesce into a single remote call"
        );
    }

    #[tokio::test]
    async fn expired_entry_is_reembedded() {
        let embedder = create_test_embedder(MockEmbeddingProvider::new("test-model", 3));
        let cached = CachedEmbedder::with_ttl(Arc::clone(&embedder), Duration::from_millis(50));

        let _ = cached.embed_one("aging query").await.expect("first embed");
        tokio::time::sleep(Duration::from_millis(150)).await;
        let _ = cached.embed_one("aging query").await.expect("second embed");

        assert_eq!(
            embedder.inner_provider().recorded_batch_sizes(),
            vec![1, 1],
            "expired entry must trigger a fresh remote call"
        );
    }

    #[tokio::test]
    async fn metadata_delegates_to_inner() {
        let embedder = create_test_embedder(MockEmbeddingProvider::new("test-model", 3));
        let cached = CachedEmbedder::new(embedder);
        assert_eq!(cached.dimension(), 3);
        assert_eq!(cached.model_name(), "test-model");
        assert!(cached.is_healthy());
    }
}
