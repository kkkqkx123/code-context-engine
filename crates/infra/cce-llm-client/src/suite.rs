//! Bridge from CCE configuration and error types to llm-suite.
//!
//! This module is the single assembly point for llm-suite objects: it owns
//! the process-wide [`LlmGateway`], converts resolved CCE connections into
//! provider definitions and profiles, and converts llm-suite errors back
//! into [`LlmError`] so existing callers keep their error handling.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use cce_config::global::{ResolvedChatConfig, ResolvedEmbeddingConfig, ResolvedLlmConnection};
use cce_config::modules::ServiceType;
use cce_llm::{ChatConfig, ChatResult, LlmClient, LlmError, Message, MessageRole};
use cce_types::error::common::TimeoutError;

static GATEWAY: OnceLock<llm_suite_gateway::LlmGateway> = OnceLock::new();
static TOKEN_SINK: OnceLock<GatewayMetricsSink> = OnceLock::new();

/// Process-wide gateway. Breakers and rate limiters live in the gateway
/// keyed by base URL, so sharing one instance preserves the previous
/// per-endpoint sharing across embedder, chat and rerank clients.
///
/// Production entry points must call [`init_gateway`] before any request so
/// the gateway is constructed together with its metrics sink. Tests may rely
/// on lazy construction without metrics.
pub fn global_gateway() -> &'static llm_suite_gateway::LlmGateway {
    GATEWAY.get_or_init(|| {
        let gateway = llm_suite_gateway::LlmGateway::new();
        match TOKEN_SINK.get() {
            Some(sink) => gateway
                .with_token_metrics(std::sync::Arc::new(sink.clone()))
                .with_request_probe(llm_suite_gateway::RequestProbe {
                    on_request: Some(probe_on_request),
                    on_response: Some(probe_on_response),
                    on_stream_start: None,
                }),
            None => gateway.with_request_probe(llm_suite_gateway::RequestProbe {
                on_request: Some(probe_on_request),
                on_response: Some(probe_on_response),
                on_stream_start: None,
            }),
        }
    })
}

/// Registry-backed implementation of the llm-suite gateway metrics sinks.
///
/// Installed once at engine startup via [`init_global_token_metrics`]; the
/// gateway reports token usage, request latency/outcome and retry counts
/// through it under the `llm_gateway_*` dashboard caliber.
#[derive(Debug, Clone)]
pub struct GatewayMetricsSink {
    registry: cce_metrics::MetricsRegistry,
}

/// Latency histogram buckets (milliseconds), shared by the gateway latency
/// instruments.
const GATEWAY_LATENCY_BUCKETS: [f64; 8] = [10.0, 50.0, 100.0, 250.0, 500.0, 1000.0, 2500.0, 5000.0];

impl GatewayMetricsSink {
    /// Builds a sink writing into the given registry.
    pub fn new(registry: &cce_metrics::MetricsRegistry) -> Self {
        Self {
            registry: registry.clone(),
        }
    }
}

impl llm_suite_client::TokenUsageSink for GatewayMetricsSink {
    fn record_token_usage(&self, report: &llm_suite_client::LlmUsageReport) {
        let model = report.context.model.as_deref().unwrap_or("unknown");
        self.registry
            .counter("llm_gateway_tokens_prompt_total", &[("model", model)])
            .add(report.usage.prompt_tokens as u64);
        self.registry
            .counter("llm_gateway_tokens_completion_total", &[("model", model)])
            .add(report.usage.completion_tokens as u64);
    }
}

impl llm_suite_client::LlmMetricsSink for GatewayMetricsSink {
    fn record_first_byte(&self, duration_ms: f64, context: &llm_suite_client::LlmCallContext) {
        let model = context.model.as_deref().unwrap_or("unknown");
        self.registry
            .histogram(
                "llm_gateway_first_byte_latency_ms",
                GATEWAY_LATENCY_BUCKETS.to_vec(),
                &[("model", model)],
            )
            .observe(duration_ms);
    }

    fn record_request(
        &self,
        duration_ms: f64,
        success: bool,
        error_kind: Option<&str>,
        context: &llm_suite_client::LlmCallContext,
    ) {
        let model = context.model.as_deref().unwrap_or("unknown");
        let status = if success {
            "ok"
        } else {
            error_kind.unwrap_or("error")
        };
        self.registry
            .counter(
                "llm_gateway_requests_total",
                &[("model", model), ("status", status)],
            )
            .increment();
        self.registry
            .histogram(
                "llm_gateway_request_latency_ms",
                GATEWAY_LATENCY_BUCKETS.to_vec(),
                &[("model", model)],
            )
            .observe(duration_ms);
    }

    fn record_retry(&self, context: &llm_suite_client::LlmCallContext) {
        let model = context.model.as_deref().unwrap_or("unknown");
        self.registry
            .counter("llm_gateway_retries_total", &[("model", model)])
            .increment();
    }

    fn record_stream_stats(
        &self,
        stats: &llm_suite_types::llm::StreamStats,
        completion_tokens: u32,
        context: &llm_suite_client::LlmCallContext,
    ) {
        let model = context.model.as_deref().unwrap_or("unknown");
        self.registry
            .histogram(
                "llm_gateway_stream_first_chunk_latency_ms",
                GATEWAY_LATENCY_BUCKETS.to_vec(),
                &[("model", model)],
            )
            .observe(stats.time_to_first_chunk as f64);
        self.registry
            .histogram(
                "llm_gateway_stream_duration_ms",
                GATEWAY_LATENCY_BUCKETS.to_vec(),
                &[("model", model)],
            )
            .observe(stats.stream_duration as f64);
        self.registry
            .counter("llm_gateway_stream_chunks_total", &[("model", model)])
            .add(stats.chunk_count as u64);
        self.registry
            .counter(
                "llm_gateway_stream_completion_tokens_total",
                &[("model", model)],
            )
            .add(u64::from(completion_tokens));
    }
}

/// Typed request observation hooks. These are plain function pointers (no
/// captured state) and forward into `tracing`, complementing the aggregate
/// metrics recorded by [`GatewayMetricsSink`].
fn probe_on_request(
    request: &llm_suite_types::llm::LlmRequest,
    profile: &llm_suite_types::llm::LlmProfile,
) {
    tracing::debug!(
        profile_id = %request.profile_id,
        model = %profile.model,
        "llm gateway request"
    );
}

fn probe_on_response(
    request: &llm_suite_types::llm::LlmRequest,
    result: &Result<llm_suite_types::llm::LlmResult, llm_suite_codec::error::LlmError>,
    elapsed_ms: f64,
) {
    match result {
        Ok(_) => tracing::debug!(
            profile_id = %request.profile_id,
            elapsed_ms,
            "llm gateway response"
        ),
        Err(error) => tracing::warn!(
            profile_id = %request.profile_id,
            elapsed_ms,
            error = %error,
            "llm gateway response failed"
        ),
    }
}

/// Constructs the process-wide gateway together with its metrics sink.
///
/// Call once during engine startup before any request; a second call is
/// ignored so late initialization can never replace an active gateway.
pub fn init_gateway(registry: &cce_metrics::MetricsRegistry) {
    let sink = GatewayMetricsSink::new(registry);
    let _ = TOKEN_SINK.set(sink.clone());
    let _ = GATEWAY.set(
        llm_suite_gateway::LlmGateway::new()
            .with_token_metrics(std::sync::Arc::new(sink))
            .with_request_probe(llm_suite_gateway::RequestProbe {
                on_request: Some(probe_on_request),
                on_response: Some(probe_on_response),
                on_stream_start: None,
            }),
    );
}

/// Installs the process-wide gateway metrics sink.
///
/// Kept as a thin alias over [`init_gateway`] for existing call sites.
pub fn init_global_token_metrics(registry: &cce_metrics::MetricsRegistry) {
    init_gateway(registry);
}

/// Stable profile-id namespace: one profile per model key and service so
/// re-registering one model never clobbers another.
pub fn profile_id_for(model_key: &str, service: ServiceType) -> String {
    let slug = match service {
        ServiceType::Embedding => "embedding",
        ServiceType::Chat => "chat",
        ServiceType::Rerank => "rerank",
        ServiceType::Completion => "completion",
    };
    format!("cce-{slug}-{model_key}")
}

/// Joins a provider base URL and an endpoint path the way the previous
/// HTTP layer did.
pub fn full_endpoint_url(base_url: &str, endpoint_path: &str) -> String {
    format!(
        "{}/{}",
        base_url.trim_end_matches('/'),
        endpoint_path.trim_start_matches('/')
    )
}

/// Converts a per-minute provider budget into a token-bucket config.
/// A zero budget means unlimited and yields no limiter.
fn rate_limit_for(per_minute: u32) -> Option<llm_suite_types::llm::RateLimitConfig> {
    if per_minute == 0 {
        return None;
    }
    let requests_per_second = f64::from(per_minute) / 60.0;
    Some(llm_suite_types::llm::RateLimitConfig {
        requests_per_second,
        burst: requests_per_second.ceil() as u32,
    })
}

fn no_proxy_for(list: &[String]) -> Option<Vec<String>> {
    if list.is_empty() {
        None
    } else {
        Some(list.to_vec())
    }
}

fn resilience_key(base_url: &str, provider_id: &str) -> String {
    format!("{base_url}::{provider_id}")
}

fn resilience_from_parts(
    base_url: &str,
    provider_id: &str,
    rate_limit_per_minute: u32,
    breaker: &cce_config::modules::CircuitBreakerConfig,
    max_retries: u32,
    retry_delay_ms: u64,
) -> llm_suite_client::Resilience {
    let gateway = global_gateway();
    let key = resilience_key(base_url, provider_id);
    let mut stack = llm_suite_client::Resilience::new();
    if breaker.enabled {
        stack = stack.with_breaker(gateway.shared_breaker(
            &key,
            llm_suite_client::CircuitBreakerConfig {
                min_samples: breaker.min_samples.max(1),
                failure_threshold: f64::from(breaker.failure_ratio),
                open_duration_ms: breaker.open_duration_ms.max(1),
                half_open_max_probes: breaker.half_open_probes.max(1),
            },
        ));
    }
    if rate_limit_per_minute > 0 {
        let rps = f64::from(rate_limit_per_minute) / 60.0;
        let burst = rps.ceil() as u32;
        stack = stack.with_limiter(gateway.shared_limiter(&key, rps, burst));
    }
    stack = stack.with_retry(llm_suite_common::retry::RetryPolicy {
        max_retries,
        base_delay_ms: retry_delay_ms,
        exponential_backoff: true,
    });
    stack
}

/// Builds the shared resilience stack for an embedding model, registering
/// its breaker and limiter under the same per-upstream key the chat path
/// uses so one provider shares one set of protection components.
pub fn embedding_resilience(resolved: &ResolvedEmbeddingConfig) -> llm_suite_client::Resilience {
    resilience_from_parts(
        &resolved.base_url,
        &resolved.provider_id,
        resolved.rate_limit,
        &resolved.circuit_breaker,
        resolved.max_retries,
        resolved.retry_delay_ms,
    )
}

/// Builds the shared resilience stack for a rerank model.
pub fn rerank_resilience(connection: &ResolvedLlmConnection) -> llm_suite_client::Resilience {
    resilience_from_parts(
        &connection.base_url,
        &connection.provider_id,
        connection.rate_limit,
        &connection.circuit_breaker,
        connection.max_retries,
        connection.retry_delay_ms,
    )
}

/// Converts the sampling-based CCE breaker settings into the llm-suite config.
pub fn circuit_breaker_config(
    config: &cce_config::modules::CircuitBreakerConfig,
) -> Option<llm_suite_types::llm::CircuitBreakerConfig> {
    if !config.enabled {
        return None;
    }
    Some(llm_suite_types::llm::CircuitBreakerConfig {
        min_samples: config.min_samples.max(1),
        failure_threshold: f64::from(config.failure_ratio),
        open_duration_ms: config.open_duration_ms.max(1),
        half_open_max_probes: config.half_open_probes.max(1),
    })
}

fn metadata_from_headers(headers: &HashMap<String, String>) -> Option<llm_suite_types::Metadata> {
    if headers.is_empty() {
        return None;
    }
    Some(
        headers
            .iter()
            .map(|(key, value)| (key.clone(), serde_json::Value::String(value.clone())))
            .collect(),
    )
}

fn metadata_from_params(
    params: &HashMap<String, serde_json::Value>,
) -> Option<llm_suite_types::Metadata> {
    if params.is_empty() {
        return None;
    }
    Some(params.clone())
}

fn compat_from_config(
    config: &cce_config::modules::ProviderCompatConfig,
) -> llm_suite_types::llm::ProviderCompat {
    llm_suite_types::llm::ProviderCompat {
        supports_developer_role: config.supports_developer_role,
        supports_mid_convo_system_messages: config.supports_mid_convo_system_messages,
        supports_long_cache_retention: config.supports_long_cache_retention,
        supports_cache_control_on_tools: None,
        max_tokens_field: config.max_tokens_field.map(|field| match field {
            cce_config::modules::MaxTokenField::MaxCompletionTokens => {
                llm_suite_types::llm::LlmMaxTokenField::MaxCompletionTokens
            }
            cce_config::modules::MaxTokenField::MaxTokens => {
                llm_suite_types::llm::LlmMaxTokenField::MaxTokens
            }
        }),
        tool_result_images: None,
    }
}

fn identity_from_config(
    config: &cce_config::modules::LlmIdentityConfig,
) -> llm_suite_types::llm::LlmIdentity {
    llm_suite_types::llm::LlmIdentity {
        user_agent: config.user_agent.clone(),
        app_name: config.app_name.clone(),
        app_url: config.app_url.clone(),
    }
}

fn transport_from_config(
    config: &cce_config::modules::LlmHttpTransportConfig,
) -> llm_suite_types::llm::LlmHttpTransport {
    llm_suite_types::llm::LlmHttpTransport {
        connect_timeout_secs: config.connect_timeout_secs,
        danger_accept_invalid_certs: config.danger_accept_invalid_certs,
    }
}

/// Builds the shared provider definition for a resolved connection.
pub fn provider_definition(
    connection: &ResolvedLlmConnection,
) -> llm_suite_types::llm::LlmProviderDefinition {
    llm_suite_types::llm::LlmProviderDefinition {
        id: connection.provider_id.clone(),
        name: None,
        description: None,
        base_url: Some(connection.base_url.clone()),
        auth: None,
        default_headers: metadata_from_headers(&connection.extra_headers),
        format: llm_suite_types::llm::LlmFormat::OpenaiChat,
        model_discovery: None,
        api_version: None,
        metadata: None,
        proxy: connection.proxy_url.clone(),
        no_proxy: no_proxy_for(&connection.no_proxy),
        rate_limit: rate_limit_for(connection.rate_limit),
        compat: connection.compat.as_ref().and_then(|config| {
            let converted = compat_from_config(config);
            if converted.is_empty() {
                None
            } else {
                Some(converted)
            }
        }),
        identity: connection.identity.as_ref().map(identity_from_config),
        transport: connection.transport.as_ref().map(transport_from_config),
        ws: None,
        env: connection.env.clone(),
    }
}

/// Registers the provider definition on the global gateway. Registering is
/// idempotent and replaces the previous entry under the same id.
pub fn ensure_provider_registered(connection: &ResolvedLlmConnection) -> Result<(), LlmError> {
    global_gateway()
        .register_provider_definition(provider_definition(connection))
        .map_err(|err| LlmError::config(format!("Failed to register LLM provider: {err}")))
}

/// Builds the chat profile for a resolved chat model. Per-call generation
/// parameters stay on the request; only connection-level settings land here.
pub fn chat_profile(
    model_key: &str,
    resolved: &ResolvedChatConfig,
    connection: &ResolvedLlmConnection,
) -> llm_suite_types::llm::LlmProfile {
    llm_suite_types::llm::LlmProfile {
        id: profile_id_for(model_key, ServiceType::Chat),
        name: model_key.to_string(),
        format: llm_suite_types::llm::LlmFormat::OpenaiChat,
        provider_id: Some(connection.provider_id.clone()),
        model: resolved.model.clone(),
        api_key: connection.api_keys.first().cloned(),
        base_url: Some(full_endpoint_url(
            &connection.base_url,
            &connection.endpoint_path,
        )),
        request_limits: None,
        generation: None,
        supported_thinking_levels: Vec::new(),
        timeout: Some(connection.timeout_secs),
        max_retries: Some(connection.max_retries),
        retry_delay: Some(connection.retry_delay_ms),
        headers: metadata_from_headers(&connection.extra_headers),
        metadata: None,
        tool_call_protocol: None,
        auth: None,
        custom_body: None,
        custom_body_enabled: None,
        query_params: metadata_from_params(&connection.extra_params),
        stream_options: None,
        context_window_size: None,
        max_output_tokens: None,
        prompt_caching: None,
        proxy: connection.proxy_url.clone(),
        no_proxy: no_proxy_for(&connection.no_proxy),
        circuit_breaker: circuit_breaker_config(&connection.circuit_breaker),
        compat: None,
        identity: None,
        transport: None,
        ws: None,
        env: None,
        token_estimation: resolved.token_estimation.clone(),
    }
}

/// Builds an instance estimator from an optional per-model token estimation
/// configuration.
///
/// Invalid coefficients or tokenizer combinations fail fast; explicitly
/// requested local tokenizers are checked before the estimator is returned.
/// `label` names the model kind (`embedding` / `chat`) in error messages.
pub fn token_estimator_from_config(
    config: Option<&cce_config::modules::TokenEstimationConfig>,
    label: &str,
) -> Result<Arc<llm_suite_token::estimation::TokenEstimator>, LlmError> {
    let Some(config) = config else {
        return Ok(Arc::new(
            llm_suite_token::estimation::TokenEstimator::default(),
        ));
    };
    config
        .validate()
        .map_err(|error| LlmError::config(format!("invalid {label} token_estimation: {error}")))?;
    if let Some(spec) = &config.tokenizer {
        use llm_suite_types::llm::TokenizerKind;
        if matches!(spec.kind, TokenizerKind::Tiktoken | TokenizerKind::Hf) {
            llm_suite_token::resolve_tokenizer_checked(Some(spec)).map_err(|error| {
                LlmError::config(format!(
                    "configured {label} tokenizer cannot be resolved: {error}"
                ))
            })?;
        }
    }
    Ok(Arc::new(
        llm_suite_token::estimation::TokenEstimator::from_config(config),
    ))
}

/// Registers the chat profile on the global gateway and returns its id.
pub fn ensure_chat_profile(
    model_key: &str,
    resolved: &ResolvedChatConfig,
    connection: &ResolvedLlmConnection,
) -> Result<String, LlmError> {
    ensure_provider_registered(connection)?;
    let profile = chat_profile(model_key, resolved, connection);
    let id = profile.id.clone();
    global_gateway()
        .register_profile(profile)
        .map_err(|err| LlmError::config(format!("Failed to register chat profile: {err}")))?;
    Ok(id)
}

/// Renders a body/query parameter value as a plain string.
pub fn query_string(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        _ => value.to_string(),
    }
}

/// Builds the llm-suite rerank config for a dedicated `/rerank` endpoint.
pub fn rerank_endpoint_config(
    connection: &ResolvedLlmConnection,
    endpoint_url: impl Into<String>,
    model: impl Into<String>,
) -> llm_suite_rerank::RerankConfig {
    let mut config = llm_suite_rerank::RerankConfig::new(endpoint_url, model);
    config.timeout_secs = connection.timeout_secs;
    config.api_key = connection.api_keys.first().cloned();
    config.proxy = connection.proxy_url.clone();
    config.no_proxy = connection.no_proxy.clone();
    config.headers = connection.extra_headers.clone();
    config.query_params = connection
        .extra_params
        .iter()
        .map(|(key, value)| (key.clone(), query_string(value)))
        .collect();
    config
}

/// Builds the llm-suite chat endpoint for generative reranking.
pub fn generative_chat_endpoint(
    connection: &ResolvedLlmConnection,
    endpoint_url: impl Into<String>,
    model: impl Into<String>,
) -> llm_suite_rerank::GenerativeChatEndpoint {
    let mut endpoint = llm_suite_rerank::GenerativeChatEndpoint::new(endpoint_url, model);
    endpoint.api_key = connection.api_keys.first().cloned();
    endpoint.proxy = connection.proxy_url.clone();
    endpoint.no_proxy = connection.no_proxy.clone();
    endpoint.headers = connection.extra_headers.clone();
    endpoint.query_params = connection
        .extra_params
        .iter()
        .map(|(key, value)| (key.clone(), query_string(value)))
        .collect();
    endpoint
}
/// Body substrings that mark a 429 as account/billing exhaustion rather
/// than throttling. Mirrors the previous HTTP layer's quota signals.
fn is_quota_message(message: &str) -> bool {
    let lower = message.to_lowercase();
    [
        "quota",
        "billing",
        "insufficient",
        "credit",
        "payment",
        "topup",
    ]
    .iter()
    .any(|signal| lower.contains(signal))
}

fn map_status_error(status: Option<u16>, message: String) -> LlmError {
    match status {
        Some(401) | Some(403) => LlmError::Auth(message),
        Some(404) => LlmError::ModelNotFound(message),
        Some(code) => LlmError::HttpStatus {
            status: code,
            message,
        },
        None => LlmError::Api(message),
    }
}

/// Single 429 classifier shared by all three call paths: quota-like bodies
/// are permanent billing failures, other 429s carry the provider's
/// retry-after window. The substring heuristic is inherently fragile and
/// lives here so future replacements touch one site.
fn map_rate_limit(message: String, retry_after_ms: Option<u64>) -> LlmError {
    if is_quota_message(&message) {
        LlmError::QuotaExhausted(message)
    } else {
        LlmError::RateLimitExceeded(retry_after_ms.unwrap_or(5000))
    }
}

/// Converts a gateway chat error into the CCE error contract.
pub fn map_chat_error(error: llm_suite_codec::error::LlmError) -> LlmError {
    use llm_suite_codec::error::LlmError as SuiteError;
    match error {
        SuiteError::RateLimited { retry_after_ms } => {
            LlmError::RateLimitExceeded(retry_after_ms.unwrap_or(5000))
        }
        SuiteError::CircuitOpen => {
            LlmError::CircuitBreakerOpen("llm-suite circuit breaker is open".to_string())
        }
        SuiteError::ProxyError(message) => LlmError::config(format!("proxy error: {message}")),
        SuiteError::Timeout(ms) => {
            LlmError::Timeout(TimeoutError(format!("LLM request timed out after {ms}ms")))
        }
        SuiteError::AuthError(message) => LlmError::Auth(message),
        SuiteError::ContextLengthExceeded(message) => LlmError::ContextLengthExceeded(message),
        SuiteError::InvalidResponse(message) => LlmError::InvalidResponse(message),
        SuiteError::ConfigError(message)
        | SuiteError::ProfileNotFound(message)
        | SuiteError::CodecNotFound(message) => LlmError::config(message),
        SuiteError::UnsupportedFormat(format) => {
            LlmError::config(format!("unsupported LLM format: {format:?}"))
        }
        SuiteError::ProviderError {
            status,
            message,
            retry_after_ms,
        } => {
            if status == Some(429) {
                map_rate_limit(message, retry_after_ms)
            } else {
                map_status_error(status, message)
            }
        }
        SuiteError::HttpError(error) => {
            if error.is_timeout() {
                LlmError::Timeout(TimeoutError(format!("LLM request timed out: {error}")))
            } else {
                LlmError::http(error.to_string())
            }
        }
        SuiteError::SerializationError(error) => {
            LlmError::InvalidResponse(format!("failed to serialize LLM request: {error}"))
        }
        SuiteError::StreamError(message) => LlmError::InvalidResponse(message),
        SuiteError::ToolNotFound(message) => LlmError::InvalidInput(message),
        SuiteError::Cancelled => LlmError::Internal("LLM request was cancelled".to_string()),
        other => LlmError::Internal(format!("llm-suite error: {other:?}")),
    }
}

/// Converts an llm-suite embedding error into the CCE error contract.
pub fn map_embedding_error(error: llm_suite_embedding::EmbeddingError) -> LlmError {
    use llm_suite_embedding::EmbeddingError as SuiteError;
    match error {
        SuiteError::Config(message) => LlmError::config(message),
        SuiteError::InvalidRequest(message) => LlmError::InvalidInput(message),
        SuiteError::Decode(message) => LlmError::InvalidResponse(message),
        SuiteError::Transport(message) => LlmError::http(message),
        SuiteError::Timeout => {
            LlmError::Timeout(TimeoutError("embedding request timed out".to_string()))
        }
        SuiteError::CircuitOpen => {
            LlmError::CircuitBreakerOpen("embedding circuit breaker is open".to_string())
        }
        SuiteError::Provider {
            status: 429,
            message,
            retry_after_ms,
        } => map_rate_limit(message, retry_after_ms),
        SuiteError::Provider {
            status, message, ..
        } => map_status_error(Some(status), message),
    }
}

/// Converts an llm-suite rerank error into the CCE error contract.
pub fn map_rerank_error(error: llm_suite_rerank::RerankError) -> LlmError {
    use llm_suite_rerank::RerankError as SuiteError;
    match error {
        SuiteError::Config(message) => LlmError::config(message),
        SuiteError::InvalidRequest(message) => LlmError::InvalidInput(message),
        SuiteError::Decode(message) => LlmError::InvalidResponse(message),
        SuiteError::Transport(message) => LlmError::http(message),
        SuiteError::Timeout => {
            LlmError::Timeout(TimeoutError("rerank request timed out".to_string()))
        }
        SuiteError::CircuitOpen => {
            LlmError::CircuitBreakerOpen("rerank circuit breaker is open".to_string())
        }
        SuiteError::Provider {
            status: 429,
            message,
            retry_after_ms,
        } => map_rate_limit(message, retry_after_ms),
        SuiteError::Provider {
            status, message, ..
        } => map_status_error(Some(status), message),
    }
}

fn suite_role(role: &MessageRole) -> llm_suite_types::message::MessageRole {
    match role {
        MessageRole::System => llm_suite_types::message::MessageRole::System,
        MessageRole::User => llm_suite_types::message::MessageRole::User,
        MessageRole::Assistant => llm_suite_types::message::MessageRole::Assistant,
    }
}

fn generation_params(config: &ChatConfig) -> llm_suite_types::llm::LlmGenerationParams {
    let mut params = llm_suite_types::llm::LlmGenerationParams {
        temperature: Some(f64::from(config.temperature)),
        max_tokens: Some(config.max_tokens),
        top_p: Some(f64::from(config.top_p)),
        frequency_penalty: config.frequency_penalty.map(f64::from),
        presence_penalty: config.presence_penalty.map(f64::from),
        seed: config.seed.and_then(|seed| u64::try_from(seed).ok()),
        ..Default::default()
    };
    if !config.stop_sequences.is_empty() {
        params.stop = Some(config.stop_sequences.clone());
    }
    if let Some(format) = &config.response_format {
        let kind = if format.format_type.contains("json") {
            llm_suite_types::llm::ResponseFormatKind::JsonObject
        } else {
            llm_suite_types::llm::ResponseFormatKind::Text
        };
        params.response_format = Some(llm_suite_types::llm::LlmResponseFormat {
            kind: Some(kind),
            ..Default::default()
        });
    }
    params
}

/// Chat client backed by the shared llm-suite gateway. It implements the
/// CCE [`LlmClient`] port so existing consumers keep working unchanged.
#[derive(Debug, Clone)]
pub struct SuiteChatClient {
    profile_id: String,
    token_estimation: Option<llm_suite_types::llm::TokenEstimationConfig>,
}

impl SuiteChatClient {
    /// Creates a client bound to an already-registered gateway profile.
    pub fn new(profile_id: impl Into<String>) -> Self {
        Self {
            profile_id: profile_id.into(),
            token_estimation: None,
        }
    }

    /// Attaches the chat model's token estimation configuration so local
    /// request sizing follows the same rule as the gateway.
    pub fn with_token_estimation(
        mut self,
        token_estimation: Option<cce_config::modules::TokenEstimationConfig>,
    ) -> Self {
        self.token_estimation = token_estimation;
        self
    }

    /// Returns the bound gateway profile id.
    pub fn profile_id(&self) -> &str {
        &self.profile_id
    }
}

impl LlmClient for SuiteChatClient {
    async fn chat(
        &self,
        messages: &[Message],
        config: &ChatConfig,
    ) -> Result<ChatResult, LlmError> {
        let request = llm_suite_types::llm::LlmRequest {
            profile_id: self.profile_id.clone(),
            messages: messages
                .iter()
                .map(|message| {
                    llm_suite_types::message::Message::text(
                        suite_role(&message.role),
                        message.content.as_str(),
                    )
                })
                .collect(),
            request_limits: None,
            generation: Some(generation_params(config)),
            tools: None,
            tool_call_protocol: None,
            locked_tool_call_protocol: None,
            execution_id: None,
            stream: None,
            dead_loop_detection: None,
            timeout_ms: config.timeout_ms,
            prompt_caching: None,
            token_estimation: self.token_estimation.clone(),
            cached_content: None,
            extra_headers: metadata_from_headers(&config.extra_headers),
            conversation: None,
        };
        let response = global_gateway()
            .generate(&request, None)
            .await
            .map_err(map_chat_error)?;
        let prompt_tokens = response
            .usage
            .as_ref()
            .map(|usage| usage.prompt_tokens)
            .unwrap_or(0);
        let completion_tokens = response
            .usage
            .as_ref()
            .map(|usage| usage.completion_tokens)
            .unwrap_or(0);
        let total_tokens = response
            .usage
            .as_ref()
            .map(|usage| usage.total_tokens)
            .unwrap_or(0);
        Ok(ChatResult {
            content: response.content.unwrap_or_default(),
            prompt_tokens: u64::from(prompt_tokens),
            completion_tokens: u64::from(completion_tokens),
            total_tokens: u64::from(total_tokens),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connection() -> ResolvedLlmConnection {
        ResolvedLlmConnection {
            provider_id: "acme".to_string(),
            api_keys: vec!["sk-test".to_string()],
            api_key_file: None,
            base_url: "https://api.acme.test/v1".to_string(),
            endpoint_path: "chat/completions".to_string(),
            timeout_secs: 30,
            max_retries: 3,
            retry_delay_ms: 1000,
            rate_limit: 60,
            circuit_breaker: cce_config::modules::CircuitBreakerConfig::default(),
            proxy_url: None,
            no_proxy: vec!["localhost".to_string()],
            extra_headers: HashMap::new(),
            extra_params: HashMap::new(),
            compat: None,
            identity: None,
            transport: None,
            env: None,
        }
    }

    #[test]
    fn profile_ids_are_namespaced_by_service() {
        assert_eq!(profile_id_for("m", ServiceType::Chat), "cce-chat-m");
        assert_eq!(
            profile_id_for("m", ServiceType::Embedding),
            "cce-embedding-m"
        );
        assert_eq!(profile_id_for("m", ServiceType::Rerank), "cce-rerank-m");
    }

    #[test]
    fn rate_limit_converts_minutes_to_seconds() {
        assert!(rate_limit_for(0).is_none());
        let config = rate_limit_for(60).expect("limited");
        assert!((config.requests_per_second - 1.0).abs() < f64::EPSILON);
        assert_eq!(config.burst, 1);
    }

    #[test]
    fn disabled_breaker_yields_no_config() {
        let disabled = cce_config::modules::CircuitBreakerConfig {
            enabled: false,
            ..Default::default()
        };
        assert!(circuit_breaker_config(&disabled).is_none());
        let enabled = cce_config::modules::CircuitBreakerConfig {
            enabled: true,
            ..Default::default()
        };
        let config = circuit_breaker_config(&enabled).expect("enabled");
        assert_eq!(config.open_duration_ms, enabled.open_duration_ms);
        assert_eq!(config.min_samples, enabled.min_samples);
    }

    #[test]
    fn chat_error_mapping_covers_contract_variants() {
        use llm_suite_codec::error::LlmError as SuiteError;
        assert!(matches!(
            map_chat_error(SuiteError::RateLimited {
                retry_after_ms: Some(1500)
            }),
            LlmError::RateLimitExceeded(1500)
        ));
        assert!(matches!(
            map_chat_error(SuiteError::CircuitOpen),
            LlmError::CircuitBreakerOpen(_)
        ));
        assert!(matches!(
            map_chat_error(SuiteError::AuthError("denied".to_string())),
            LlmError::Auth(_)
        ));
        assert!(matches!(
            map_chat_error(SuiteError::ProviderError {
                status: Some(429),
                message: "quota exceeded for account".to_string(),
                retry_after_ms: None,
            }),
            LlmError::QuotaExhausted(_)
        ));
        assert!(matches!(
            map_chat_error(SuiteError::ProviderError {
                status: Some(429),
                message: "slow down".to_string(),
                retry_after_ms: Some(2500),
            }),
            LlmError::RateLimitExceeded(2500)
        ));
        assert!(matches!(
            map_chat_error(SuiteError::ContextLengthExceeded("too long".to_string())),
            LlmError::ContextLengthExceeded(_)
        ));
    }

    #[test]
    fn provider_definition_carries_connection_settings() {
        let definition = provider_definition(&connection());
        assert_eq!(definition.id, "acme");
        assert_eq!(
            definition.base_url.as_deref(),
            Some("https://api.acme.test/v1")
        );
        assert!(definition.rate_limit.is_some());
        assert_eq!(definition.no_proxy, Some(vec!["localhost".to_string()]));
    }

    #[test]
    fn token_estimator_from_config_rejects_invalid_settings() {
        let negative = cce_config::modules::TokenEstimationConfig {
            cjk_factor: Some(-1.0),
            ..Default::default()
        };
        assert!(token_estimator_from_config(Some(&negative), "chat").is_err());

        let bad_spec = cce_config::modules::TokenEstimationConfig {
            tokenizer: Some(cce_config::modules::TokenizerSpec {
                kind: cce_config::modules::TokenizerKind::Auto,
                encoding: Some(cce_config::modules::TiktokenEncoding::O200kBase),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(token_estimator_from_config(Some(&bad_spec), "chat").is_err());
    }

    #[test]
    fn chat_client_retains_token_estimation_config() {
        let token_estimation = cce_config::modules::TokenEstimationConfig {
            latin_factor: Some(0.3),
            ..Default::default()
        };
        let client = SuiteChatClient::new("cce-chat-m")
            .with_token_estimation(Some(token_estimation.clone()));
        assert_eq!(client.token_estimation, Some(token_estimation));
    }

    #[test]
    fn chat_profile_uses_full_endpoint_and_bypass() {
        let resolved = ResolvedChatConfig {
            provider_id: "acme".to_string(),
            api_keys: vec!["sk-test".to_string()],
            api_key_file: None,
            base_url: "https://api.acme.test/v1".to_string(),
            endpoint_path: "chat/completions".to_string(),
            timeout_secs: 30,
            max_retries: 3,
            retry_delay_ms: 1000,
            proxy_url: None,
            extra_headers: HashMap::new(),
            extra_params: HashMap::new(),
            model: "m".to_string(),
            temperature: 0.2,
            max_tokens: 100,
            top_p: 1.0,
            max_input_tokens: 1000,
            token_estimation: None,
        };
        let profile = chat_profile("m", &resolved, &connection());
        assert_eq!(
            profile.base_url.as_deref(),
            Some("https://api.acme.test/v1/chat/completions")
        );
        assert_eq!(profile.no_proxy, Some(vec!["localhost".to_string()]));
    }
}
