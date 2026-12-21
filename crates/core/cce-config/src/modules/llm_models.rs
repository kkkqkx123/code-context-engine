//! LLM Provider and Model Configuration
//!
//! Provides unified provider registration and model configuration for all LLM services.
//!
//! # Architecture
//!
//! - **Providers**: Define connection details (base_url, api_keys, endpoints) once
//! - **Models**: Define service-specific metadata (dimension, temperature, etc.)
//! - Each model references exactly one provider by ID; provider routing/failover is not handled here
//!
//! # Example
//!
//! ```toml
//! [llm.providers.openai]
//! name = "OpenAI"
//! base_url = "https://api.openai.com/v1"
//! api_keys = ["${OPENAI_API_KEY}"]
//!
//! [llm.embedding_models.text-embedding-3-small]
//! provider_id = "openai"
//! model = "text-embedding-3-small"
//! vector_dimension = 1536
//!
//! [llm.chat_models.gpt-4o]
//! provider_id = "openai"
//! model = "gpt-4o"
//! temperature = 0.7
//! ```

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::serde_helpers::empty_string_as_none;
use crate::validation::{Validate, ValidationResult};
use cce_types::error::config::ConfigValidationError;
use cce_types::llm::ProviderType;

// Re-use shared default value functions
use super::defaults::{
    default_llm_max_retries as default_max_retries, default_retry_delay, default_timeout,
};

/// Service type for endpoint routing
#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceType {
    Embedding,
    Chat,
    Rerank,
    Completion,
}

/// Provider configuration - defines connection details
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderConfig {
    /// Provider ID (unique identifier)
    #[serde(skip)]
    pub id: String,

    /// Display name
    pub name: String,

    /// Whether this provider is enabled (default: true)
    #[serde(default = "default_enabled")]
    pub enabled: bool,

    /// Provider type (local or remote).
    ///
    /// This is currently declarative metadata: runtime behavior such as
    /// rate limiting and retries is configured explicitly per provider.
    #[serde(default)]
    pub provider_type: ProviderType,

    /// API keys (can be empty when auth is handled elsewhere)
    #[serde(default)]
    pub api_keys: Vec<String>,

    /// Base URL for API endpoint
    pub base_url: String,

    /// Optional endpoint overrides (service_type -> endpoint_path)
    /// If not specified, uses default paths:
    /// - embedding: "embeddings"
    /// - chat: "chat/completions"
    /// - rerank: "rerank"
    #[serde(default)]
    pub endpoints: HashMap<ServiceType, String>,

    /// Request timeout in seconds
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,

    /// Maximum retry attempts
    #[serde(default = "default_max_retries")]
    pub max_retries: u32,

    /// Initial retry delay in milliseconds
    #[serde(default = "default_retry_delay")]
    pub retry_delay_ms: u64,

    /// Maximum requests per minute sent to this provider (0 = no limit).
    ///
    /// Shared by all models of this provider: embedding, chat and rerank
    /// clients throttle against the same bucket so the combined request rate
    /// stays below the upstream limit.
    ///
    /// The token bucket's burst capacity is derived from this rate
    /// (`ceil(rate / 60)`), so a low rate also serializes short bursts. The
    /// default keeps interactive queries from queueing behind each other while
    /// still acting as a safety net; 429 responses extend an adaptive window
    /// when the upstream is stricter. Set it to the provider's documented
    /// limit, or 0 for a local server with no limit.
    #[serde(default = "default_rate_limit")]
    pub rate_limit: u32,

    /// Circuit breaker settings protecting this provider's upstream.
    #[serde(default)]
    pub circuit_breaker: CircuitBreakerConfig,

    /// Proxy URL for every request this provider serves (optional).
    ///
    /// A model may narrow this further with its own `proxy_url`.
    #[serde(deserialize_with = "empty_string_as_none", default)]
    pub proxy_url: Option<String>,

    /// Hosts that bypass `proxy`: domain names (with or without a leading
    /// dot), CIDR blocks, or `*`.
    #[serde(default)]
    pub no_proxy: Vec<String>,

    /// Extra HTTP headers
    #[serde(default)]
    pub extra_headers: HashMap<String, String>,

    /// Path to file containing API key (alternative to api_keys)
    #[serde(deserialize_with = "empty_string_as_none", default)]
    pub api_key_file: Option<String>,

    /// Provider compatibility opinions (optional). Overrides auto-detection.
    #[serde(default)]
    pub compat: Option<ProviderCompatConfig>,

    /// Client identity headers (optional).
    #[serde(default)]
    pub identity: Option<LlmIdentityConfig>,

    /// Connection-level HTTP transport tuning (optional).
    #[serde(default)]
    pub transport: Option<LlmHttpTransportConfig>,

    /// Environment overlay used during auth resolution (optional).
    #[serde(default)]
    pub env: Option<std::collections::HashMap<String, String>>,
}

/// Circuit breaker configuration for an LLM provider
///
/// The breaker is shared per upstream base URL (same granularity as the rate
/// limiter); its settings are taken from the first provider that registers
/// the upstream. Fields pass through to the llm-suite breaker unchanged.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CircuitBreakerConfig {
    /// Whether circuit breaking is enabled (default: true)
    #[serde(default = "default_circuit_breaker_enabled")]
    pub enabled: bool,
    /// Minimum number of recent requests sampled before the breaker may trip
    /// (default: 10)
    #[serde(default = "default_circuit_breaker_min_samples")]
    pub min_samples: u32,
    /// Failure ratio (0.0-1.0) over the sample window that opens the circuit
    /// (default: 0.5)
    #[serde(default = "default_circuit_breaker_failure_ratio")]
    pub failure_ratio: f32,
    /// Recovery time in milliseconds before the circuit goes half-open
    /// (default: 60000)
    #[serde(default = "default_circuit_breaker_open_duration_ms")]
    pub open_duration_ms: u64,
    /// Maximum probe requests allowed while half-open (default: 1)
    #[serde(default = "default_circuit_breaker_half_open_probes")]
    pub half_open_probes: u32,
}

impl Default for CircuitBreakerConfig {
    fn default() -> Self {
        Self {
            enabled: default_circuit_breaker_enabled(),
            min_samples: default_circuit_breaker_min_samples(),
            failure_ratio: default_circuit_breaker_failure_ratio(),
            open_duration_ms: default_circuit_breaker_open_duration_ms(),
            half_open_probes: default_circuit_breaker_half_open_probes(),
        }
    }
}

fn default_circuit_breaker_enabled() -> bool {
    true
}

fn default_circuit_breaker_min_samples() -> u32 {
    10
}

fn default_circuit_breaker_failure_ratio() -> f32 {
    0.5
}

fn default_circuit_breaker_open_duration_ms() -> u64 {
    60_000
}

fn default_circuit_breaker_half_open_probes() -> u32 {
    1
}

impl Validate for ProviderConfig {
    fn validate_structured(&self) -> ValidationResult {
        if !self.enabled {
            return Ok(());
        }

        let mut errors = Vec::new();

        if self.id.is_empty() {
            errors.push(ConfigValidationError::missing_field("provider.id"));
        }
        if self.base_url.is_empty() {
            errors.push(ConfigValidationError::invalid_field(
                "base_url",
                format!("Provider {} has empty base_url", self.id),
            ));
        }
        if self.rate_limit > MAX_RATE_LIMIT {
            errors.push(ConfigValidationError::out_of_range(
                "rate_limit",
                self.rate_limit.to_string(),
                "0",
                MAX_RATE_LIMIT.to_string(),
            ));
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(ConfigValidationError::multiple(errors))
        }
    }
}

impl ProviderConfig {
    /// Default endpoint path for a service type
    pub fn default_endpoint_path(service: ServiceType) -> &'static str {
        match service {
            ServiceType::Embedding => "embeddings",
            ServiceType::Chat => "chat/completions",
            ServiceType::Rerank => "rerank",
            ServiceType::Completion => "completions",
        }
    }

    /// Get the endpoint path for a specific service type, honoring the
    /// `endpoints` override map when present.
    pub fn get_endpoint_path(&self, service: ServiceType) -> String {
        self.endpoints
            .get(&service)
            .cloned()
            .unwrap_or_else(|| Self::default_endpoint_path(service).to_string())
    }

    /// Get the full endpoint URL for a specific service type
    pub fn get_endpoint(&self, service: ServiceType) -> String {
        format!(
            "{}/{}",
            self.base_url.trim_end_matches('/'),
            self.get_endpoint_path(service)
        )
    }
}

/// Upper bound for the configured rate limit (requests per minute), guarding
/// against misconfiguration.
const MAX_RATE_LIMIT: u32 = 10_000;

impl Default for ProviderConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            enabled: default_enabled(),
            provider_type: ProviderType::default(),
            api_keys: Vec::new(),
            base_url: String::new(),
            endpoints: HashMap::new(),
            timeout_secs: default_timeout(),
            max_retries: default_max_retries(),
            retry_delay_ms: default_retry_delay(),
            rate_limit: default_rate_limit(),
            circuit_breaker: CircuitBreakerConfig::default(),
            proxy_url: None,
            no_proxy: Vec::new(),
            extra_headers: HashMap::new(),
            api_key_file: None,
            compat: None,
            identity: None,
            transport: None,
            env: None,
        }
    }
}

fn default_rate_limit() -> u32 {
    600
}

fn default_enabled() -> bool {
    true
}

/// Embedding model configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmbeddingModelConfig {
    /// Reference to provider ID
    pub provider_id: String,

    /// Model name
    pub model: String,

    /// Vector dimension (required)
    pub vector_dimension: usize,

    /// `dimensions` request parameter sent to the API. Only set for models
    /// supporting output truncation (e.g. OpenAI text-embedding-3-*);
    /// fixed-dimension models (e.g. BAAI/bge-m3) reject the parameter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_dimensions: Option<usize>,

    /// API model name (if different from model ID)
    #[serde(default)]
    pub api_model_name: Option<String>,

    /// Proxy URL for this model only (optional).
    ///
    /// Overrides the provider's `proxy_url`, so a proxy can be scoped to a
    /// single model instead of every request the provider serves. Unset
    /// falls back to the provider setting; no setting means a direct
    /// connection.
    #[serde(deserialize_with = "empty_string_as_none", default)]
    pub proxy_url: Option<String>,

    /// Maximum tokens per batch request
    #[serde(default = "default_max_batch_tokens")]
    pub max_batch_tokens: usize,

    /// Maximum tokens per single text item
    #[serde(default = "default_max_item_tokens")]
    pub max_item_tokens: usize,

    /// Preprocessor configuration
    #[serde(default)]
    pub preprocessor: PreprocessorConfig,

    /// Per-model token estimation overrides. At embedder assembly the
    /// resolved estimator (real tokenizer if resolvable) is derived
    /// from this configuration and injected into chunk budgets,
    /// summary generation, and query annotation, so every pricing
    /// surface counts with the same rule the embedding provider uses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_estimation: Option<TokenEstimationConfig>,
}

/// Local tokenizer backend selected for an embedding model.
///
/// `Auto` keeps the llm-suite profile shape; this host has no model-default
/// tokenizer mapping, so `Auto` prices with the coefficient heuristic.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TokenizerKind {
    #[default]
    Auto,
    Heuristic,
    Tiktoken,
    Hf,
}

/// OpenAI BPE encoding supported by the local tiktoken backend.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TiktokenEncoding {
    O200kBase,
    Cl100kBase,
    P50kBase,
    P50kEdit,
    R50kBase,
}

/// Local tokenizer selection for an embedding model.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TokenizerSpec {
    /// Backend selector. Defaults to `auto`.
    #[serde(default)]
    pub kind: TokenizerKind,
    /// Required for `kind = "tiktoken"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<TiktokenEncoding>,
    /// Required for `kind = "hf"`; must be a local regular file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<std::path::PathBuf>,
    /// Whether the HF tokenizer counts its own special tokens (default: false).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub add_special_tokens: Option<bool>,
}

impl TokenizerSpec {
    /// Reject combinations that cannot be resolved or would silently ignore
    /// user intent.
    pub fn validate_fields(&self) -> Result<(), String> {
        match self.kind {
            TokenizerKind::Tiktoken => {
                if self.encoding.is_none() {
                    return Err(
                        "tokenizer.encoding is required when kind = \"tiktoken\"".to_string()
                    );
                }
                if self.path.is_some() {
                    return Err("tokenizer.path is only valid when kind = \"hf\"".to_string());
                }
                if self.add_special_tokens.is_some() {
                    return Err(
                        "tokenizer.add_special_tokens is only valid when kind = \"hf\"".to_string(),
                    );
                }
            }
            TokenizerKind::Hf => {
                let Some(path) = self.path.as_ref() else {
                    return Err("tokenizer.path is required when kind = \"hf\"".to_string());
                };
                if path.as_os_str().is_empty() {
                    return Err("tokenizer.path must not be empty".to_string());
                }
                let display = path.to_string_lossy();
                if display.starts_with("http://") || display.starts_with("https://") {
                    return Err("tokenizer.path must be a local file, not a URL".to_string());
                }
                if self.encoding.is_some() {
                    return Err(
                        "tokenizer.encoding is only valid when kind = \"tiktoken\"".to_string()
                    );
                }
            }
            TokenizerKind::Auto | TokenizerKind::Heuristic => {
                if self.encoding.is_some() {
                    return Err(
                        "tokenizer.encoding is only valid when kind = \"tiktoken\"".to_string()
                    );
                }
                if self.path.is_some() {
                    return Err("tokenizer.path is only valid when kind = \"hf\"".to_string());
                }
                if self.add_special_tokens.is_some() {
                    return Err(
                        "tokenizer.add_special_tokens is only valid when kind = \"hf\"".to_string(),
                    );
                }
            }
        }
        Ok(())
    }
}

/// Per-model token estimation overrides (mirrors the llm-suite profile
/// shape so TOML configuration is identical on both sides).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct TokenEstimationConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cjk_factor: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latin_factor: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol_factor: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whitespace_factor: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other_unicode_factor: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_overhead: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_overhead: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_pixels_per_token: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_base_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_image_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachment_overhead: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokenizer: Option<TokenizerSpec>,
}

impl TokenEstimationConfig {
    /// Validate coefficient ranges and tokenizer selector combinations
    /// before assembly derives an estimator from this profile.
    pub fn validate_fields(&self) -> Result<(), String> {
        let factors = [
            ("cjk_factor", self.cjk_factor),
            ("latin_factor", self.latin_factor),
            ("symbol_factor", self.symbol_factor),
            ("whitespace_factor", self.whitespace_factor),
            ("other_unicode_factor", self.other_unicode_factor),
        ];
        for (name, value) in factors {
            if let Some(value) = value
                && (!value.is_finite() || value < 0.0)
            {
                return Err(format!("{name} must be a finite non-negative number"));
            }
        }
        if let Some(value) = self.image_pixels_per_token
            && (!value.is_finite() || value <= 0.0)
        {
            return Err("image_pixels_per_token must be a finite positive number".to_string());
        }
        if let Some(tokenizer) = &self.tokenizer {
            tokenizer.validate_fields()?;
        }
        Ok(())
    }
}

impl Default for EmbeddingModelConfig {
    fn default() -> Self {
        Self {
            provider_id: String::new(),
            model: String::new(),
            vector_dimension: 0,
            request_dimensions: None,
            api_model_name: None,
            proxy_url: None,
            max_batch_tokens: default_max_batch_tokens(),
            max_item_tokens: default_max_item_tokens(),
            preprocessor: PreprocessorConfig::default(),
            token_estimation: None,
        }
    }
}

/// Chat model configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatModelConfig {
    /// Reference to provider ID
    pub provider_id: String,

    /// Model name
    pub model: String,

    /// Temperature parameter
    #[serde(default = "default_temperature")]
    pub temperature: f32,

    /// Maximum output tokens
    #[serde(default = "default_max_output_tokens")]
    pub max_tokens: u32,

    /// Top-p parameter
    #[serde(default = "default_top_p")]
    pub top_p: f32,

    /// Maximum input tokens
    #[serde(default = "default_max_input_tokens")]
    pub max_input_tokens: usize,

    /// Proxy URL for this model only (optional).
    ///
    /// Overrides the provider's `proxy_url`; unset falls back to it.
    #[serde(deserialize_with = "empty_string_as_none", default)]
    pub proxy_url: Option<String>,

    /// Extra parameters (provider-specific)
    #[serde(default)]
    pub extra_params: HashMap<String, serde_json::Value>,

    /// Per-model token estimation overrides. Mirrors the embedding
    /// model's field so chat-side token budgets (including search
    /// result annotation) can price with the owning model's rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_estimation: Option<TokenEstimationConfig>,
}

impl Default for ChatModelConfig {
    fn default() -> Self {
        Self {
            provider_id: String::new(),
            model: String::new(),
            temperature: default_temperature(),
            max_tokens: default_max_output_tokens(),
            top_p: default_top_p(),
            max_input_tokens: default_max_input_tokens(),
            proxy_url: None,
            extra_params: HashMap::new(),
            token_estimation: None,
        }
    }
}

/// Rerank model execution mode
///
/// `Generative` scores candidates through a chat-completion prompt; it works
/// with any chat-capable LLM. `CrossEncoder` calls a dedicated `/rerank`
/// endpoint (Cohere-compatible schema, e.g. BAAI/bge-reranker-* on SiliconFlow)
/// and requires the provider to expose that endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum RerankMode {
    /// Score candidates with a chat-completions scoring prompt (default).
    #[serde(rename = "generative")]
    #[default]
    Generative,
    /// Score candidates with a dedicated `/rerank` (cross-encoder) endpoint.
    #[serde(rename = "cross_encoder")]
    CrossEncoder,
}

/// Rerank model configuration
///
/// Holds the model resolution contract (`provider_id` + `model` + `mode`)
/// plus the token-budget surface the provider enforces before a call:
/// per-model token estimation and the input budgets documented per
/// field. Runtime rerank parameters (candidates, temperature, timeout,
/// ...) come exclusively from the `[rerank]` section (`RerankConfig`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RerankModelConfig {
    /// Reference to provider ID
    pub provider_id: String,

    /// Model name
    pub model: String,

    /// Execution mode: generative (chat prompt) or cross-encoder (dedicated endpoint)
    #[serde(default)]
    pub mode: RerankMode,

    /// Proxy URL for this model only (optional).
    ///
    /// Overrides the provider's `proxy_url`; unset falls back to it.
    #[serde(deserialize_with = "empty_string_as_none", default)]
    pub proxy_url: Option<String>,

    /// Per-model token estimation overrides, pricing rerank input
    /// budgets with the same rule the embedding provider uses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_estimation: Option<TokenEstimationConfig>,

    /// Total prompt budget in tokens for generative mode: template,
    /// query, candidate contents and reserved output together must fit.
    #[serde(default = "default_max_input_tokens")]
    pub max_input_tokens: usize,

    /// Per-candidate content budget in tokens (both modes).
    #[serde(default = "default_rerank_max_content_tokens")]
    pub max_content_tokens: usize,

    /// Per-pair budget in tokens for cross-encoder mode: query plus one
    /// document (plus special-token allowance) must fit.
    #[serde(default = "default_rerank_max_pair_tokens")]
    pub max_pair_tokens: usize,
}

impl Default for RerankModelConfig {
    fn default() -> Self {
        Self {
            provider_id: String::new(),
            model: String::new(),
            mode: RerankMode::Generative,
            proxy_url: None,
            token_estimation: None,
            max_input_tokens: default_max_input_tokens(),
            max_content_tokens: default_rerank_max_content_tokens(),
            max_pair_tokens: default_rerank_max_pair_tokens(),
        }
    }
}

impl RerankModelConfig {
    /// Reject zero budgets and invalid token estimation before assembly
    /// derives an estimator from this profile.
    pub fn validate_fields(&self) -> Result<(), String> {
        for (name, value) in [
            ("max_input_tokens", self.max_input_tokens),
            ("max_content_tokens", self.max_content_tokens),
            ("max_pair_tokens", self.max_pair_tokens),
        ] {
            if value == 0 {
                return Err(format!("{name} must be greater than 0"));
            }
        }
        if let Some(token_estimation) = &self.token_estimation {
            token_estimation.validate_fields()?;
        }
        Ok(())
    }
}

/// Preprocessor configuration - re-exported from embedder module
pub use super::embedder::PreprocessorConfig;

// Default value functions
fn default_max_batch_tokens() -> usize {
    8192
}

fn default_max_item_tokens() -> usize {
    8192
}

fn default_rerank_max_content_tokens() -> usize {
    512
}

fn default_rerank_max_pair_tokens() -> usize {
    512
}

fn default_temperature() -> f32 {
    0.7
}

fn default_max_output_tokens() -> u32 {
    2048
}

fn default_top_p() -> f32 {
    1.0
}

fn default_max_input_tokens() -> usize {
    8192
}

/// Compatibility opinions for an OpenAI-compatible provider.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProviderCompatConfig {
    #[serde(default)]
    pub supports_developer_role: Option<bool>,
    #[serde(default)]
    pub supports_strict_mode: Option<bool>,
    #[serde(default)]
    pub supports_mid_convo_system_messages: Option<bool>,
    #[serde(default)]
    pub supports_long_cache_retention: Option<bool>,
    #[serde(default)]
    pub max_tokens_field: Option<MaxTokenField>,
}

/// Wire field used for the OpenAI Chat output limit.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MaxTokenField {
    MaxCompletionTokens,
    MaxTokens,
}

/// Client identity headers.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LlmIdentityConfig {
    #[serde(default)]
    pub user_agent: Option<String>,
    #[serde(default)]
    pub app_name: Option<String>,
    #[serde(default)]
    pub app_url: Option<String>,
}

/// Connection-level HTTP transport tuning.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LlmHttpTransportConfig {
    #[serde(default)]
    pub connect_timeout_secs: Option<u64>,
    #[serde(default)]
    pub danger_accept_invalid_certs: Option<bool>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_estimation_validation_rejects_invalid_profiles() {
        let negative = TokenEstimationConfig {
            latin_factor: Some(-0.5),
            ..Default::default()
        };
        assert!(negative.validate_fields().is_err());

        let nan = TokenEstimationConfig {
            cjk_factor: Some(f32::NAN),
            ..Default::default()
        };
        assert!(nan.validate_fields().is_err());

        let zero_pixels = TokenEstimationConfig {
            image_pixels_per_token: Some(0.0),
            ..Default::default()
        };
        assert!(zero_pixels.validate_fields().is_err());

        let missing_encoding = TokenEstimationConfig {
            tokenizer: Some(TokenizerSpec {
                kind: TokenizerKind::Tiktoken,
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(missing_encoding.validate_fields().is_err());

        let hf_url = TokenEstimationConfig {
            tokenizer: Some(TokenizerSpec {
                kind: TokenizerKind::Hf,
                path: Some(std::path::PathBuf::from(
                    "https://example.com/tokenizer.json",
                )),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(hf_url.validate_fields().is_err());

        let stray_field = TokenEstimationConfig {
            tokenizer: Some(TokenizerSpec {
                kind: TokenizerKind::Auto,
                encoding: Some(TiktokenEncoding::Cl100kBase),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(stray_field.validate_fields().is_err());

        let valid = TokenEstimationConfig {
            cjk_factor: Some(1.0),
            latin_factor: Some(0.25),
            tokenizer: Some(TokenizerSpec {
                kind: TokenizerKind::Tiktoken,
                encoding: Some(TiktokenEncoding::Cl100kBase),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(valid.validate_fields().is_ok());
    }

    #[test]
    fn test_provider_validate_allows_empty_api_keys() {
        let provider = ProviderConfig {
            id: "openai".to_string(),
            name: "OpenAI".to_string(),
            enabled: true,
            provider_type: cce_types::llm::ProviderType::Remote,
            api_keys: Vec::new(),
            base_url: "https://api.openai.com/v1".to_string(),
            endpoints: HashMap::new(),
            timeout_secs: default_timeout(),
            max_retries: default_max_retries(),
            retry_delay_ms: default_retry_delay(),
            rate_limit: default_rate_limit(),
            circuit_breaker: CircuitBreakerConfig::default(),
            proxy_url: None,
            no_proxy: Vec::new(),
            extra_headers: HashMap::new(),
            api_key_file: None,
            compat: None,
            identity: None,
            transport: None,
            env: None,
        };

        assert!(provider.validate_structured().is_ok());
    }

    #[test]
    fn test_provider_validate_rejects_excessive_rate_limit() {
        let provider = ProviderConfig {
            id: "openai".to_string(),
            name: "OpenAI".to_string(),
            enabled: true,
            provider_type: cce_types::llm::ProviderType::Remote,
            api_keys: vec!["key".to_string()],
            base_url: "https://api.openai.com/v1".to_string(),
            endpoints: HashMap::new(),
            timeout_secs: 30,
            max_retries: 3,
            retry_delay_ms: 1000,
            rate_limit: 100_000,
            circuit_breaker: CircuitBreakerConfig::default(),
            proxy_url: None,
            no_proxy: Vec::new(),
            extra_headers: HashMap::new(),
            api_key_file: None,
            compat: None,
            identity: None,
            transport: None,
            env: None,
        };

        assert!(provider.validate_structured().is_err());
    }

    #[test]
    fn test_provider_rate_limit_serde_default_and_explicit() {
        // Default is 600/min (10 rps, burst 10) when the field is absent
        let toml_without = "id = \"a\"\nname = \"A\"\nbase_url = \"https://a.example.com\"\n";
        let provider: ProviderConfig =
            toml::from_str(toml_without).expect("default rate_limit should deserialize");
        assert_eq!(provider.rate_limit, 600);

        // Explicit 0 means unlimited
        let toml_zero =
            "id = \"a\"\nname = \"A\"\nbase_url = \"https://a.example.com\"\nrate_limit = 0\n";
        let provider: ProviderConfig =
            toml::from_str(toml_zero).expect("rate_limit 0 should deserialize");
        assert_eq!(provider.rate_limit, 0);
    }

    #[test]
    fn test_provider_validate_rejects_empty_base_url() {
        let provider = ProviderConfig {
            id: "openai".to_string(),
            name: "OpenAI".to_string(),
            enabled: true,
            provider_type: cce_types::llm::ProviderType::Remote,
            api_keys: vec!["key".to_string()],
            base_url: String::new(),
            endpoints: HashMap::new(),
            timeout_secs: default_timeout(),
            max_retries: default_max_retries(),
            retry_delay_ms: default_retry_delay(),
            rate_limit: default_rate_limit(),
            circuit_breaker: CircuitBreakerConfig::default(),
            proxy_url: None,
            no_proxy: Vec::new(),
            extra_headers: HashMap::new(),
            api_key_file: None,
            compat: None,
            identity: None,
            transport: None,
            env: None,
        };

        assert!(provider.validate_structured().is_err());
    }

    #[test]
    fn test_provider_get_endpoint_path_honors_overrides() {
        let provider = ProviderConfig {
            id: "azure".to_string(),
            name: "Azure".to_string(),
            enabled: true,
            provider_type: cce_types::llm::ProviderType::Remote,
            api_keys: vec!["key".to_string()],
            base_url: "https://res.openai.azure.com".to_string(),
            endpoints: HashMap::from([
                (
                    ServiceType::Embedding,
                    "embeddings?api-version=2024-02-01".to_string(),
                ),
                (
                    ServiceType::Chat,
                    "chat/completions?api-version=2024-02-01".to_string(),
                ),
            ]),
            timeout_secs: default_timeout(),
            max_retries: default_max_retries(),
            retry_delay_ms: default_retry_delay(),
            rate_limit: default_rate_limit(),
            circuit_breaker: CircuitBreakerConfig::default(),
            proxy_url: None,
            no_proxy: Vec::new(),
            extra_headers: HashMap::new(),
            api_key_file: None,
            compat: None,
            identity: None,
            transport: None,
            env: None,
        };

        assert_eq!(
            provider.get_endpoint_path(ServiceType::Embedding),
            "embeddings?api-version=2024-02-01"
        );
        assert_eq!(
            provider.get_endpoint_path(ServiceType::Rerank),
            "rerank",
            "unoverridden service falls back to its default path"
        );
        assert_eq!(
            provider.get_endpoint(ServiceType::Chat),
            "https://res.openai.azure.com/chat/completions?api-version=2024-02-01"
        );
    }

    #[test]
    fn test_rerank_mode_serde() {
        use serde_json::json;

        let parsed: RerankMode = serde_json::from_value(json!("cross_encoder")).expect("parse");
        assert_eq!(parsed, RerankMode::CrossEncoder);

        let parsed: RerankMode = serde_json::from_value(json!("generative")).expect("parse");
        assert_eq!(parsed, RerankMode::Generative);

        // Unknown values must be rejected loudly instead of silently defaulting.
        assert!(serde_json::from_value::<RerankMode>(json!("unknown")).is_err());
        assert_eq!(
            serde_json::to_string(&RerankMode::default()).expect("serialize"),
            "\"generative\""
        );
    }
}
