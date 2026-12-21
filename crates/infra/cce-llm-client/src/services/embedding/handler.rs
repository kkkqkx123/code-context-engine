//! Embedding Request Handler

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::config::EmbeddingConfig;
use crate::suite::{embedding_resilience, full_endpoint_url, map_embedding_error, query_string};
use cce_config::global::ResolvedEmbeddingConfig;
use cce_llm::{EmbeddingResult, EmbeddingTiming, LlmError};
use futures::stream::{self, StreamExt};
use llm_suite_client::Resilience;
use llm_suite_embedding::EmbeddingProvider;

/// One ordered batch result paired with its timing on the timed transport.
type TimedBatchResult = (usize, Result<(EmbeddingResult, EmbeddingTiming), LlmError>);

/// Transport for one embedding batch: an llm-suite provider wrapped in the
/// shared resilience stack (limiter + breaker + retry injected from the
/// gateway's per-endpoint registries, so one upstream shares one set of
/// protection components across chat/embedding/rerank).
pub struct SuiteEmbeddingTransport<P = llm_suite_embedding::OpenAICompatibleProvider> {
    provider: P,
    resilience: Resilience,
    first_call_pending: AtomicBool,
    first_call_ms: AtomicU64,
    /// Token estimator derived from the resolved model configuration.
    /// Batch budgeting counts with this instance, never with shared
    /// process state, so coexisting models keep their own rules.
    token_estimator: Arc<llm_suite_token::estimation::TokenEstimator>,
    /// Fixed provider-template overhead measured under the estimator.
    template_overhead_tokens: usize,
    /// The provider preprocessor exactly as sent upstream, so batch
    /// admission can price the final text instead of summing a content
    /// estimate and a separate literal-overhead estimate.
    preprocessor: llm_suite_embedding::PreprocessorImpl,
}

/// Derive the token estimator for a resolved embedding model.
///
/// An explicitly configured tokenizer that cannot resolve is a
/// configuration error, not a silent heuristic fallback; a model
/// without token estimation yields the coefficient default. Assembly
/// and orchestrator injection share this single derivation so index
/// and query pricing cannot drift apart.
pub fn token_estimator_from_resolved(
    resolved: &ResolvedEmbeddingConfig,
) -> Result<Arc<llm_suite_token::estimation::TokenEstimator>, LlmError> {
    token_estimator_from_token_estimation(resolved.token_estimation.as_ref(), Some(&resolved.model))
}

/// Derive the estimator for any model-kind configuration (embedding,
/// chat, rerank share this single derivation so every pricing surface
/// counts with the same rule). `model_name` only feeds the `auto`
/// tokenizer mapping for model families with a known public encoding.
pub fn token_estimator_from_token_estimation(
    token_estimation: Option<&cce_config::modules::TokenEstimationConfig>,
    model_name: Option<&str>,
) -> Result<Arc<llm_suite_token::estimation::TokenEstimator>, LlmError> {
    let Some(token_estimation) = token_estimation else {
        let estimator = Arc::new(llm_suite_token::estimation::TokenEstimator::default());
        tracing::info!(model = ?model_name, tokenizer = "heuristic", "resolved token estimator");
        return Ok(estimator);
    };
    token_estimation.validate_fields().map_err(|reason| {
        LlmError::config(format!("invalid token estimation configuration: {reason}"))
    })?;
    let effective = with_auto_tokenizer(token_estimation, model_name);
    let suite = suite_token_estimation(&effective);
    if let Some(spec) = &suite.tokenizer {
        use llm_suite_types::llm::TokenizerKind;
        if matches!(spec.kind, TokenizerKind::Tiktoken | TokenizerKind::Hf) {
            llm_suite_token::resolve_tokenizer_checked(Some(spec)).map_err(|error| {
                LlmError::config(format!("configured tokenizer cannot be resolved: {error}"))
            })?;
        }
    }
    let estimator = Arc::new(llm_suite_token::estimation::TokenEstimator::from_config(
        &suite,
    ));
    tracing::info!(
        model = ?model_name,
        tokenizer = estimator.tokenizer_id().unwrap_or("heuristic"),
        "resolved token estimator"
    );
    Ok(estimator)
}

/// Map `auto` to a concrete tiktoken encoding for model families whose
/// public encoding is known. Unmapped models keep the coefficient
/// heuristic; the mapping never invents a tokenizer for HF models,
/// which require an explicit local `tokenizer.json` path.
pub(crate) fn with_auto_tokenizer(
    config: &cce_config::modules::TokenEstimationConfig,
    model_name: Option<&str>,
) -> cce_config::modules::TokenEstimationConfig {
    use cce_config::modules::{TiktokenEncoding, TokenizerKind, TokenizerSpec};
    let Some(spec) = &config.tokenizer else {
        return config.clone();
    };
    if spec.kind != TokenizerKind::Auto {
        return config.clone();
    }
    let Some(model) = model_name else {
        return config.clone();
    };
    let lower = model.to_lowercase();
    let encoding = if lower.contains("text-embedding-3") || lower.contains("text-embedding-ada-002")
    {
        Some(TiktokenEncoding::Cl100kBase)
    } else if lower.contains("gpt-4o")
        || lower.contains("chatgpt-4o")
        || lower.contains("o1-")
        || lower.contains("o3-")
        || lower.contains("o4-")
    {
        Some(TiktokenEncoding::O200kBase)
    } else if lower.contains("gpt-4") || lower.contains("gpt-3.5") {
        Some(TiktokenEncoding::Cl100kBase)
    } else {
        None
    };
    let Some(encoding) = encoding else {
        return config.clone();
    };
    let mut effective = config.clone();
    effective.tokenizer = Some(TokenizerSpec {
        kind: TokenizerKind::Tiktoken,
        encoding: Some(encoding),
        path: None,
        add_special_tokens: None,
    });
    effective
}

/// The effective budget under an estimator (heuristic safety margin
/// applied at the budget layer); the single definition lives with the
/// estimator so admission, chunking, and rerank scale identically.
pub use cce_utils::token_estimation::effective_token_limit;

/// Measure the fixed literal overhead the provider template wraps
/// around each embedded text, under the resolved estimator.
///
/// Only literal segments count; variable template segments are the
/// text itself. The overhead is charged under the coefficient heuristic
/// as well, because the provider adds the same literal prefix/template
/// regardless of how the text length was counted.
pub fn template_overhead_tokens(
    resolved: &ResolvedEmbeddingConfig,
    estimator: &llm_suite_token::estimation::TokenEstimator,
) -> usize {
    use llm_suite_embedding::PreprocessorConfig;
    match suite_preprocessor(&resolved.preprocessor) {
        PreprocessorConfig::None => 0,
        PreprocessorConfig::Prefix { prefix } => estimator.estimate_text(&prefix),
        PreprocessorConfig::Template { template } => template
            .split("{{text}}")
            .map(|literal| estimator.estimate_text(literal))
            .sum(),
    }
}

/// Translates the CCE preprocessor configuration into the suite's
/// [`llm_suite_embedding::PreprocessorConfig`]. Nomic/Stella task types are mapped
/// to their concrete prefix/template strings here so the suite stays
/// model-agnostic.
fn suite_preprocessor(
    config: &cce_config::PreprocessorConfig,
) -> llm_suite_embedding::PreprocessorConfig {
    match config {
        cce_config::PreprocessorConfig::None => llm_suite_embedding::PreprocessorConfig::None,
        cce_config::PreprocessorConfig::Prefix { prefix } => {
            llm_suite_embedding::PreprocessorConfig::Prefix {
                prefix: prefix.clone(),
            }
        }
        cce_config::PreprocessorConfig::Template { template } => {
            llm_suite_embedding::PreprocessorConfig::Template {
                template: template.replace("{text}", "{{text}}"),
            }
        }
        cce_config::PreprocessorConfig::Nomic { task_type } => {
            llm_suite_embedding::PreprocessorConfig::Prefix {
                prefix: nomic_prefix(task_type).to_string(),
            }
        }
        cce_config::PreprocessorConfig::Stella { task_type } => {
            llm_suite_embedding::PreprocessorConfig::Template {
                template: stella_template(task_type).replace("{text}", "{{text}}"),
            }
        }
    }
}

/// Nomic-Embed task prefixes (document/query/clustering/classification).
fn nomic_prefix(task_type: &str) -> &'static str {
    match task_type {
        "search_query" => "search_query: ",
        "clustering" => "clustering: ",
        "classification" => "classification: ",
        _ => "search_document: ",
    }
}

/// Stella instruct templates for the two supported task types.
fn stella_template(task_type: &str) -> &'static str {
    match task_type {
        "s2s" => "Instruct: Retrieve semantically similar text.\nQuery: {text}",
        _ => {
            "Instruct: Given a web search query, retrieve relevant passages that answer the query.\nQuery: {text}"
        }
    }
}

pub(crate) fn suite_token_estimation(
    cfg: &cce_config::modules::TokenEstimationConfig,
) -> llm_suite_types::llm::TokenEstimationConfig {
    use llm_suite_types::llm::{TiktokenEncoding as SuiteEncoding, TokenizerKind as SuiteKind};
    let tokenizer = cfg
        .tokenizer
        .as_ref()
        .map(|spec| llm_suite_types::llm::TokenizerSpec {
            kind: match spec.kind {
                cce_config::modules::TokenizerKind::Auto => SuiteKind::Auto,
                cce_config::modules::TokenizerKind::Heuristic => SuiteKind::Heuristic,
                cce_config::modules::TokenizerKind::Tiktoken => SuiteKind::Tiktoken,
                cce_config::modules::TokenizerKind::Hf => SuiteKind::Hf,
            },
            encoding: spec.encoding.map(|encoding| match encoding {
                cce_config::modules::TiktokenEncoding::O200kBase => SuiteEncoding::O200kBase,
                cce_config::modules::TiktokenEncoding::Cl100kBase => SuiteEncoding::Cl100kBase,
                cce_config::modules::TiktokenEncoding::P50kBase => SuiteEncoding::P50kBase,
                cce_config::modules::TiktokenEncoding::P50kEdit => SuiteEncoding::P50kEdit,
                cce_config::modules::TiktokenEncoding::R50kBase => SuiteEncoding::R50kBase,
            }),
            path: spec.path.clone(),
            add_special_tokens: spec.add_special_tokens,
        });
    llm_suite_types::llm::TokenEstimationConfig {
        cjk_factor: cfg.cjk_factor,
        latin_factor: cfg.latin_factor,
        symbol_factor: cfg.symbol_factor,
        whitespace_factor: cfg.whitespace_factor,
        other_unicode_factor: cfg.other_unicode_factor,
        message_overhead: cfg.message_overhead,
        tool_overhead: cfg.tool_overhead,
        image_pixels_per_token: cfg.image_pixels_per_token,
        image_base_tokens: cfg.image_base_tokens,
        remote_image_tokens: cfg.remote_image_tokens,
        attachment_overhead: cfg.attachment_overhead,
        tokenizer,
    }
}

impl SuiteEmbeddingTransport<llm_suite_embedding::OpenAICompatibleProvider> {
    /// Builds the transport from a resolved embedding model.
    pub fn from_resolved(resolved: &ResolvedEmbeddingConfig) -> Result<Self, LlmError> {
        // The estimator travels with this transport instance; chunk
        // budgets and provider batching read it from here, so index
        // and query pricing follow the owning model even when several
        // models coexist in one process.
        let token_estimator = token_estimator_from_resolved(resolved)?;
        let template_overhead_tokens = template_overhead_tokens(resolved, &token_estimator);
        let preprocessor_config = suite_preprocessor(&resolved.preprocessor);
        let preprocessor = llm_suite_embedding::PreprocessorImpl::from_config(&preprocessor_config);
        let mut config = llm_suite_embedding::EmbeddingConfig::new(
            full_endpoint_url(&resolved.base_url, &resolved.endpoint_path),
            resolved.model.clone(),
        )
        .with_dimension(resolved.vector_dimension)
        .with_timeout(resolved.timeout_secs)
        .with_preprocessor(preprocessor_config);
        if let Some(request_dimensions) = resolved.request_dimensions {
            config = config.with_request_dimensions(request_dimensions);
        }
        if let Some(api_key) = resolved.api_keys.first() {
            config = config.with_api_key(api_key.clone());
        }
        if let Some(proxy) = resolved.proxy_url.as_deref() {
            config = config.with_proxy(proxy);
        }
        config.no_proxy = resolved.no_proxy.clone();
        config.headers = resolved.extra_headers.clone();
        config.query_params = resolved
            .extra_params
            .iter()
            .map(|(key, value)| (key.clone(), query_string(value)))
            .collect();
        let provider = llm_suite_embedding::OpenAICompatibleProvider::new(config)
            .map_err(map_embedding_error)?;

        let resilience = embedding_resilience(resolved);
        Ok(Self {
            provider,
            resilience,
            first_call_pending: AtomicBool::new(true),
            first_call_ms: AtomicU64::new(0),
            token_estimator,
            template_overhead_tokens,
            preprocessor,
        })
    }
}

impl<P: EmbeddingProvider> SuiteEmbeddingTransport<P> {
    /// Sends one batch, converting errors into the CCE contract.
    ///
    /// Rate limiting, circuit breaking and transient-failure retries are
    /// owned by the injected resilience stack (single suite-side
    /// implementation); a batch that still fails after the budget is
    /// exhausted propagates to the caller.
    pub async fn embed_batch(&self, batch: Vec<String>) -> Result<EmbeddingResult, LlmError> {
        self.embed_batch_timed(batch)
            .await
            .map(|(result, _)| result)
    }

    /// Send one batch and separate transport time from resilience overhead.
    pub async fn embed_batch_timed(
        &self,
        batch: Vec<String>,
    ) -> Result<(EmbeddingResult, EmbeddingTiming), LlmError> {
        let provider_ms = Arc::new(AtomicU64::new(0));
        let observed_ms = Arc::clone(&provider_ms);
        let first_call_ms = Arc::new(AtomicU64::new(0));
        let observed_first = Arc::clone(&first_call_ms);
        let first_pending = &self.first_call_pending;
        let recorded_first = &self.first_call_ms;
        let started = Instant::now();
        let result = self
            .resilience
            .execute(
                || llm_suite_embedding::EmbeddingError::CircuitOpen,
                || async {
                    let provider_started = Instant::now();
                    let result = self.provider.embed(&batch).await;
                    let elapsed_ms = provider_started.elapsed().as_millis() as u64;
                    observed_ms.store(elapsed_ms, Ordering::Relaxed);
                    if first_pending.swap(false, Ordering::AcqRel) {
                        observed_first.store(elapsed_ms, Ordering::Relaxed);
                        recorded_first.store(elapsed_ms, Ordering::Relaxed);
                    }
                    result
                },
            )
            .await;
        let total_ms = started.elapsed().as_millis() as u64;
        let provider_ms = provider_ms.load(Ordering::Relaxed);
        let first_call_ms = first_call_ms.load(Ordering::Relaxed);
        let result = result
            .map(|result| EmbeddingResult {
                embeddings: result.embeddings,
                prompt_tokens: result.prompt_tokens,
                total_tokens: result.total_tokens,
            })
            .map_err(map_embedding_error)?;
        Ok((
            result,
            EmbeddingTiming {
                provider_ms,
                first_call_ms,
                overhead_ms: total_ms.saturating_sub(provider_ms),
                cache_hit: false,
            },
        ))
    }

    /// Builds a transport around an injected provider for tests.
    pub fn for_testing(provider: P) -> Self {
        Self {
            provider,
            resilience: Resilience::new(),
            first_call_pending: AtomicBool::new(true),
            first_call_ms: AtomicU64::new(0),
            token_estimator: Arc::new(llm_suite_token::estimation::TokenEstimator::default()),
            template_overhead_tokens: 0,
            preprocessor: llm_suite_embedding::PreprocessorImpl::None,
        }
    }

    /// The token estimator this transport's model resolved.
    pub fn token_estimator(&self) -> &Arc<llm_suite_token::estimation::TokenEstimator> {
        &self.token_estimator
    }

    /// Fixed provider-template overhead measured for this model.
    pub fn template_overhead_tokens(&self) -> usize {
        self.template_overhead_tokens
    }

    /// Overrides the resilience stack (test-only).
    #[cfg(test)]
    pub fn with_resilience(mut self, resilience: Resilience) -> Self {
        self.resilience = resilience;
        self
    }

    /// The active resilience stack (used by tests to inspect breakers).
    pub fn resilience(&self) -> &Resilience {
        &self.resilience
    }

    /// Accesses the wrapped provider (used by tests to inspect mocks).
    pub fn provider(&self) -> &P {
        &self.provider
    }
}

/// Embedding Request Handler - handles batching and request orchestration
pub struct EmbeddingRequestHandler<P = llm_suite_embedding::OpenAICompatibleProvider> {
    /// Suite-backed batch transport
    inner: SuiteEmbeddingTransport<P>,
    /// Timing of the most recent completed request.
    timing: Mutex<EmbeddingTiming>,
    /// Local token estimate charged for the most recent `embed` call,
    /// retained as a diagnostic only; callers needing this call's own
    /// charge use `embed_counted`, which returns it directly.
    estimated_tokens: Mutex<usize>,
}

impl<P: EmbeddingProvider> EmbeddingRequestHandler<P> {
    /// Create a new request handler
    pub fn new(transport: SuiteEmbeddingTransport<P>) -> Self {
        Self {
            inner: transport,
            timing: Mutex::new(EmbeddingTiming::default()),
            estimated_tokens: Mutex::new(0),
        }
    }

    /// Accesses the underlying transport (used by tests to inspect mocks).
    pub fn transport(&self) -> &SuiteEmbeddingTransport<P> {
        &self.inner
    }

    /// Timing of the most recent request.
    pub fn last_timing(&self) -> EmbeddingTiming {
        *self
            .timing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Local token estimate charged for the most recent request.
    pub fn last_estimated_tokens(&self) -> usize {
        *self
            .estimated_tokens
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Clear the diagnostic timing before starting a request.
    pub fn reset_timing(&self) {
        *self
            .timing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = EmbeddingTiming::default();
    }

    /// Generate embeddings with batching.
    pub async fn embed(
        &self,
        texts: &[&str],
        config: &EmbeddingConfig,
    ) -> Result<EmbeddingResult, LlmError> {
        self.embed_counted(texts, config).await.0
    }

    /// Generate embeddings and return this call's own priced token
    /// total alongside the result, so metrics attribution never reads
    /// state another concurrent call may have overwritten.
    pub async fn embed_counted(
        &self,
        texts: &[&str],
        config: &EmbeddingConfig,
    ) -> (Result<EmbeddingResult, LlmError>, usize) {
        if texts.is_empty() {
            return (Ok(EmbeddingResult::default()), 0);
        }

        let costs = self.costs_for(texts);
        let estimated_tokens: usize = costs.iter().sum();
        *self
            .estimated_tokens
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = estimated_tokens;
        let batches = match self.create_batches_with_costs(texts, &costs, config) {
            Ok(batches) => batches,
            Err(error) => return (Err(error), estimated_tokens),
        };
        if batches.is_empty() {
            return (Ok(EmbeddingResult::default()), estimated_tokens);
        }

        self.reset_timing();
        let mut timing = EmbeddingTiming::default();
        let concurrency = config.max_concurrency.max(1).min(batches.len());
        if concurrency <= 1 || batches.len() == 1 {
            let mut all_embeddings = Vec::new();
            let mut total_prompt_tokens = 0u64;
            let mut total_tokens = 0u64;
            for batch in &batches {
                let owned: Vec<String> = batch.iter().map(|text| (*text).to_string()).collect();
                let (result, batch_timing) = match self.inner.embed_batch_timed(owned).await {
                    Ok(outcome) => outcome,
                    Err(error) => return (Err(error), estimated_tokens),
                };
                timing.provider_ms += batch_timing.provider_ms;
                timing.first_call_ms += batch_timing.first_call_ms;
                timing.overhead_ms += batch_timing.overhead_ms;
                all_embeddings.extend(result.embeddings);
                total_prompt_tokens += result.prompt_tokens;
                total_tokens += result.total_tokens;
            }
            *self
                .timing
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = timing;
            self.warn_on_estimate_deviation(estimated_tokens, total_prompt_tokens);
            return (
                Ok(EmbeddingResult {
                    embeddings: all_embeddings,
                    prompt_tokens: total_prompt_tokens,
                    total_tokens,
                }),
                estimated_tokens,
            );
        }

        let owned_batches: Vec<(usize, Vec<String>)> = batches
            .iter()
            .enumerate()
            .map(|(idx, batch)| (idx, batch.iter().map(|text| (*text).to_string()).collect()))
            .collect();
        let transport = &self.inner;
        let mut ordered: Vec<TimedBatchResult> =
            stream::iter(owned_batches.into_iter().map(|(idx, owned)| async move {
                let result = transport.embed_batch_timed(owned).await;
                (idx, result)
            }))
            .buffer_unordered(concurrency)
            .collect()
            .await;
        ordered.sort_by_key(|(idx, _)| *idx);

        let mut all_embeddings = Vec::new();
        let mut total_prompt_tokens = 0u64;
        let mut total_tokens = 0u64;
        for (_, result) in ordered {
            let (result, batch_timing) = match result {
                Ok(outcome) => outcome,
                Err(error) => return (Err(error), estimated_tokens),
            };
            timing.provider_ms += batch_timing.provider_ms;
            timing.first_call_ms += batch_timing.first_call_ms;
            timing.overhead_ms += batch_timing.overhead_ms;
            all_embeddings.extend(result.embeddings);
            total_prompt_tokens += result.prompt_tokens;
            total_tokens += result.total_tokens;
        }
        *self
            .timing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = timing;
        self.warn_on_estimate_deviation(estimated_tokens, total_prompt_tokens);

        (
            Ok(EmbeddingResult {
                embeddings: all_embeddings,
                prompt_tokens: total_prompt_tokens,
                total_tokens,
            }),
            estimated_tokens,
        )
    }

    /// Per-text token costs priced on the final text exactly as the
    /// provider sends it upstream (preprocessor applied), so boundary
    /// token merges between template literals and content are counted
    /// the way the server counts them. Priced once, shared by admission
    /// and metrics.
    fn costs_for(&self, texts: &[&str]) -> Vec<usize> {
        texts
            .iter()
            .map(|text| {
                let prepared = self.inner.preprocessor.preprocess(text);
                self.inner.token_estimator.estimate_text(&prepared)
            })
            .collect()
    }

    /// Surface systematic divergence between the provider's reported
    /// prompt tokens and the local estimate (heuristic counts can
    /// drift from the model's real tokenizer). Observation only: the
    /// estimate is never recalibrated from the response.
    fn warn_on_estimate_deviation(&self, estimated_tokens: usize, prompt_tokens: u64) {
        let estimated = estimated_tokens as u64;
        if estimated == 0 || prompt_tokens == 0 {
            return;
        }
        let ratio = prompt_tokens as f64 / estimated as f64;
        if !(0.8..=1.25).contains(&ratio) {
            tracing::warn!(
                estimated_tokens = estimated,
                prompt_tokens,
                ratio,
                "provider token count diverges from local estimate"
            );
        }
    }

    /// Create batches based on token limits (test entry point; the
    /// production path prices once via `costs_for`).
    #[cfg(test)]
    fn create_batches<'a>(
        &self,
        texts: &[&'a str],
        config: &EmbeddingConfig,
    ) -> Result<Vec<Vec<&'a str>>, LlmError> {
        let costs = self.costs_for(texts);
        self.create_batches_with_costs(texts, &costs, config)
    }

    fn create_batches_with_costs<'a>(
        &self,
        texts: &[&'a str],
        costs: &[usize],
        config: &EmbeddingConfig,
    ) -> Result<Vec<Vec<&'a str>>, LlmError> {
        if config.max_batch_tokens == 0 {
            return Err(LlmError::invalid_input(
                "max_batch_tokens must be greater than zero",
            ));
        }
        let estimator = &self.inner.token_estimator;
        let max_item_tokens = effective_token_limit(config.max_item_tokens, estimator);
        let max_batch_tokens = effective_token_limit(config.max_batch_tokens, estimator);
        let mut batches: Vec<Vec<&str>> = Vec::new();
        let mut current_batch: Vec<&str> = Vec::new();
        let mut current_tokens = 0usize;

        for (text, &tokens) in texts.iter().zip(costs.iter()) {
            if tokens > max_item_tokens && max_item_tokens > 0 {
                return Err(LlmError::token_limit_exceeded(tokens, max_item_tokens));
            }

            if current_tokens + tokens > max_batch_tokens && !current_batch.is_empty() {
                batches.push(std::mem::take(&mut current_batch));
                current_tokens = 0;
            }

            current_batch.push(text);
            current_tokens += tokens;
        }

        if !current_batch.is_empty() {
            batches.push(current_batch);
        }

        Ok(batches)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use llm_suite_embedding::mock::{MockEmbeddingProvider, MockEmbeddingStep};
    use std::collections::HashMap;

    fn test_resolved() -> ResolvedEmbeddingConfig {
        ResolvedEmbeddingConfig {
            provider_id: "test".to_string(),
            base_url: "http://localhost:1".to_string(),
            api_keys: Vec::new(),
            model: "test-model".to_string(),
            vector_dimension: 8,
            request_dimensions: None,
            preprocessor: cce_config::PreprocessorConfig::None,
            max_batch_tokens: 8192,
            max_item_tokens: 2048,
            timeout_secs: 5,
            max_retries: 0,
            retry_delay_ms: 1,
            rate_limit: 0,
            circuit_breaker: cce_config::modules::CircuitBreakerConfig {
                enabled: false,
                ..Default::default()
            },
            proxy_url: None,
            no_proxy: Vec::new(),
            extra_headers: HashMap::new(),
            api_key_file: None,
            extra_params: HashMap::new(),
            endpoint_path: "embeddings".to_string(),
            token_estimation: None,
        }
    }

    /// An explicitly configured HF tokenizer whose file does not exist
    /// fails assembly instead of silently degrading chunk budgets to
    /// the coefficient heuristic.
    #[test]
    fn from_resolved_rejects_unresolvable_explicit_tokenizer() {
        use cce_config::modules::{TokenEstimationConfig, TokenizerKind, TokenizerSpec};
        let mut resolved = test_resolved();
        resolved.token_estimation = Some(TokenEstimationConfig {
            tokenizer: Some(TokenizerSpec {
                kind: TokenizerKind::Hf,
                path: Some(std::path::PathBuf::from("/definitely/not/a/tokenizer.json")),
                ..Default::default()
            }),
            ..Default::default()
        });
        let error = SuiteEmbeddingTransport::from_resolved(&resolved)
            .err()
            .expect("unresolvable explicit tokenizer must fail assembly");
        assert!(
            error.to_string().contains("tokenizer"),
            "error names the tokenizer failure: {error}"
        );
    }

    #[test]
    fn from_resolved_rejects_invalid_token_estimation_coefficients() {
        let mut resolved = test_resolved();
        resolved.token_estimation = Some(cce_config::modules::TokenEstimationConfig {
            latin_factor: Some(f32::NAN),
            ..Default::default()
        });
        let error = SuiteEmbeddingTransport::from_resolved(&resolved)
            .err()
            .expect("invalid coefficients must fail assembly");
        assert!(
            error.to_string().contains("latin_factor"),
            "error names the invalid coefficient: {error}"
        );
    }

    #[test]
    fn template_overhead_is_charged_under_the_heuristic() {
        let mut resolved = test_resolved();
        // A real tokenizer keeps the safety margin at 1.0 so the exact
        // boundary arithmetic below stays meaningful.
        resolved.token_estimation = Some(cce_config::modules::TokenEstimationConfig {
            tokenizer: Some(cce_config::modules::TokenizerSpec {
                kind: cce_config::modules::TokenizerKind::Tiktoken,
                encoding: Some(cce_config::modules::TiktokenEncoding::O200kBase),
                ..Default::default()
            }),
            ..Default::default()
        });
        resolved.preprocessor = cce_config::PreprocessorConfig::Prefix {
            prefix: "search_document: ".to_string(),
        };
        let estimator = token_estimator_from_resolved(&resolved).expect("estimator");
        let overhead = template_overhead_tokens(&resolved, &estimator);
        assert!(
            overhead > 0,
            "literal prefix must be charged under heuristic"
        );

        let text = "hello world";
        let content = estimator.estimate_text(text);
        // Admission prices the final sent text (prefix applied), so the
        // charged cost is the prefixed encoding, not content plus a
        // separately summed overhead.
        let priced = estimator.estimate_text(&format!("search_document: {text}"));
        assert!(
            priced > content,
            "literal prefix must be charged in the priced text"
        );
        assert!(overhead > 0);
        let too_tight = EmbeddingConfig {
            max_item_tokens: priced - 1,
            ..Default::default()
        };
        let handler = EmbeddingRequestHandler::new(
            SuiteEmbeddingTransport::from_resolved(&resolved).expect("transport"),
        );
        assert!(matches!(
            handler.create_batches(&[text], &too_tight),
            Err(LlmError::TokenLimitExceeded(_, _))
        ));
        let exact = EmbeddingConfig {
            max_item_tokens: priced,
            ..Default::default()
        };
        assert!(handler.create_batches(&[text], &exact).is_ok());

        let batch_limit = priced * 2 - 1;
        let batch_config = EmbeddingConfig {
            max_item_tokens: priced,
            max_batch_tokens: batch_limit,
            ..Default::default()
        };
        let batches = handler
            .create_batches(&[text, text], &batch_config)
            .expect("batches");
        assert_eq!(
            batches.len(),
            2,
            "template overhead must be counted against the batch budget"
        );
    }

    fn test_handler() -> EmbeddingRequestHandler {
        let transport = SuiteEmbeddingTransport::from_resolved(&test_resolved())
            .expect("test transport should build");
        EmbeddingRequestHandler::new(transport)
    }

    #[test]
    fn rejects_item_over_token_limit() {
        let config = EmbeddingConfig {
            max_item_tokens: 1,
            ..Default::default()
        };
        let result = test_handler().create_batches(&["this input is too long"], &config);
        assert!(matches!(result, Err(LlmError::TokenLimitExceeded(_, 1))));
    }

    #[test]
    fn rejects_zero_batch_limit() {
        let config = EmbeddingConfig {
            max_batch_tokens: 0,
            ..Default::default()
        };
        let result = test_handler().create_batches(&["text"], &config);
        assert!(matches!(result, Err(LlmError::InvalidInput(_))));
    }

    fn retrying_transport(
        provider: MockEmbeddingProvider,
    ) -> SuiteEmbeddingTransport<MockEmbeddingProvider> {
        SuiteEmbeddingTransport::for_testing(provider).with_resilience(
            Resilience::new().with_retry(llm_suite_common::retry::RetryPolicy {
                max_retries: 2,
                base_delay_ms: 1,
                exponential_backoff: true,
            }),
        )
    }

    #[test]
    fn retry_floor_honors_retry_after_hint() {
        let policy = llm_suite_common::retry::RetryPolicy {
            max_retries: 3,
            base_delay_ms: 10,
            exponential_backoff: true,
        };
        assert_eq!(policy.delay_for_attempt_with_floor(1, 400), 400);
        assert_eq!(policy.delay_for_attempt_with_floor(1, 1), 10);
        assert_eq!(policy.delay_for_attempt_with_floor(2, 0), 20);
    }

    #[tokio::test]
    async fn retries_transient_failure_until_success() {
        let mock = MockEmbeddingProvider::with_steps(vec![
            MockEmbeddingStep::Fail(llm_suite_embedding::EmbeddingError::Timeout),
            MockEmbeddingStep::Respond,
        ]);
        let transport = retrying_transport(mock);

        let result = transport
            .embed_batch(vec!["first".to_string(), "second".to_string()])
            .await
            .expect("second attempt succeeds");

        assert_eq!(result.embeddings.len(), 2);
        assert_eq!(
            transport.provider().recorded_batch_sizes(),
            vec![2, 2],
            "the same batch is replayed, never split"
        );
    }

    #[tokio::test]
    async fn retry_budget_exhaustion_reports_the_failure() {
        let mock = MockEmbeddingProvider::with_steps(
            (0..3)
                .map(|_| MockEmbeddingStep::Fail(llm_suite_embedding::EmbeddingError::Timeout))
                .collect(),
        );
        let transport = retrying_transport(mock);

        let error = transport
            .embed_batch(vec!["text".to_string()])
            .await
            .expect_err("budget of two retries is exhausted");

        assert!(matches!(error, LlmError::Timeout(_)));
        assert_eq!(transport.provider().recorded_batch_sizes(), vec![1, 1, 1]);
    }

    #[tokio::test]
    async fn permanent_failure_is_not_retried() {
        let mock = MockEmbeddingProvider::with_steps(
            (0..3)
                .map(|_| {
                    MockEmbeddingStep::Fail(llm_suite_embedding::EmbeddingError::InvalidRequest(
                        "model does not support this input".to_string(),
                    ))
                })
                .collect(),
        );
        let transport = retrying_transport(mock);

        let error = transport
            .embed_batch(vec!["text".to_string()])
            .await
            .expect_err("invalid request is permanent");

        assert!(matches!(error, LlmError::InvalidInput(_)));
        assert_eq!(transport.provider().recorded_batch_sizes(), vec![1]);
    }

    #[tokio::test]
    async fn rate_limit_retry_after_is_propagated() {
        let mock = MockEmbeddingProvider::with_steps(vec![MockEmbeddingStep::Fail(
            llm_suite_embedding::EmbeddingError::Provider {
                status: 429,
                message: "slow down".to_string(),
                retry_after_ms: Some(1200),
            },
        )]);
        let transport = SuiteEmbeddingTransport::for_testing(mock);

        let error = transport
            .embed_batch(vec!["text".to_string()])
            .await
            .expect_err("single attempt surfaces the limit");
        assert!(matches!(error, LlmError::RateLimitExceeded(1200)));
    }

    #[tokio::test]
    async fn concurrent_batches_preserve_input_order() {
        let mock = MockEmbeddingProvider::new("mock", 8);
        let transport = SuiteEmbeddingTransport::for_testing(mock);
        let handler = EmbeddingRequestHandler::new(transport);
        let config = EmbeddingConfig {
            max_batch_tokens: 10,
            max_item_tokens: 1000,
            max_concurrency: 4,
            ..Default::default()
        };
        let texts = [
            "alpha distinct content one",
            "beta distinct content two",
            "gamma distinct content three",
            "delta distinct content four",
            "epsilon distinct content five",
            "zeta distinct content six",
        ];
        let refs: Vec<&str> = texts.to_vec();
        let batches = handler
            .create_batches(&refs, &config)
            .expect("batches form");
        assert!(batches.len() > 1, "test needs multiple batches");

        let result = handler
            .embed(&refs, &config)
            .await
            .expect("concurrent embed succeeds");
        assert_eq!(result.embeddings.len(), texts.len());

        for (idx, text) in texts.iter().enumerate() {
            let single = handler
                .transport()
                .embed_batch(vec![(*text).to_string()])
                .await
                .expect("single probe succeeds");
            assert_eq!(
                result.embeddings[idx], single.embeddings[0],
                "position {idx} must carry its own text vector"
            );
        }
    }

    #[tokio::test]
    async fn concurrent_batches_surface_first_ordered_error() {
        let mock = MockEmbeddingProvider::with_steps(vec![
            MockEmbeddingStep::Respond,
            MockEmbeddingStep::Fail(llm_suite_embedding::EmbeddingError::Timeout),
            MockEmbeddingStep::Respond,
        ]);
        let transport = SuiteEmbeddingTransport::for_testing(mock);
        let handler = EmbeddingRequestHandler::new(transport);
        let config = EmbeddingConfig {
            max_batch_tokens: 10,
            max_item_tokens: 1000,
            max_concurrency: 4,
            ..Default::default()
        };
        let texts = [
            "alpha distinct content one",
            "beta distinct content two",
            "gamma distinct content three",
            "delta distinct content four",
            "epsilon distinct content five",
            "zeta distinct content six",
        ];
        let refs: Vec<&str> = texts.to_vec();
        let batches = handler
            .create_batches(&refs, &config)
            .expect("batches form");
        assert!(batches.len() > 1, "test needs multiple batches");

        let error = handler
            .embed(&refs, &config)
            .await
            .expect_err("one failing batch fails the whole call");
        assert!(matches!(error, LlmError::Timeout(_)));
    }
}
