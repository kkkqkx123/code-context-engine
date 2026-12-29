//! Global configuration types
//!
//! This module defines the global configuration structure that integrates
//! all module-specific configurations.
//!
//! # Single Entry Point
//!
//! `AppConfig` is the only entry point for user configuration.
//! All module configurations are defined in `config/modules/`.
//!
//! # Configuration Merging
//!
//! Global configuration can be merged with project-level configuration
//! to create runtime configuration. See `merge_with_project()` method.

mod logging;
mod merge;
mod metrics;
mod resolved;
mod sqlite;
#[cfg(test)]
mod tests;

pub use logging::{LogFormat, LogLevel, LogOutput, LoggingConfig};
pub use metrics::{MetricsAggregationConfig, MetricsConfig};
pub use resolved::{ResolvedChatConfig, ResolvedEmbeddingConfig, ResolvedLlmConnection};
pub use sqlite::{SqliteConfig, SqliteSyncMode, SqliteTempStore};

use serde::{Deserialize, Serialize};

use crate::modules::{
    AstToNlConfig, EmbedderConfig, ExportModuleConfig, GlobalCacheConfig, LicenseHeaderConfig,
    McpConfig, NestProcessorConfig, OrchestratorConfig, ProviderConfig, RelationConfig,
    RerankConfig, ScannerConfig, SearchModuleConfig, SummaryConfig, SymbolResolutionConfig,
    WikiExportConfig,
};
use crate::modules::{Bm25Config, LocalVectorConfig, QdrantConfig, VectorBackend};
use crate::modules::{ChatModelConfig, EmbeddingModelConfig, RerankModelConfig};
use crate::modules::{
    FulltextBackend, FulltextRemoteConfig, MetadataBackend, MetadataRemoteConfig,
};
use crate::validation::{ConfigWarning, Validate, ValidationResult};
use cce_types::error::{ConfigError, config::ConfigValidationError};

/// Database configuration (combines vector backends, SQLite, and BM25)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DatabaseConfig {
    /// Vector backend selection (local default, qdrant optional).
    pub vector_backend: VectorBackend,
    /// Embedded local vector engine configuration.
    pub vector_local: LocalVectorConfig,
    /// Qdrant vector database configuration (remote branch only).
    pub qdrant: QdrantConfig,
    /// SQLite metadata database configuration
    pub sqlite: SqliteConfig,
    /// BM25 index configuration
    pub bm25: Bm25Config,
    /// Metadata storage backend selection.
    pub metadata_backend: MetadataBackend,
    /// Remote relation branch parameters.
    pub metadata_remote: MetadataRemoteConfig,
    /// Fulltext storage backend selection.
    pub fulltext_backend: FulltextBackend,
    /// Remote fulltext branch parameters.
    pub fulltext_remote: FulltextRemoteConfig,
    /// Advanced switch allowing non-preset backend combinations.
    ///
    /// Official presets always pass; any other combination is rejected
    /// unless this flag is set explicitly (risk acknowledged by operator).
    pub allow_nonstandard_backends: bool,
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            vector_backend: VectorBackend::Local,
            vector_local: LocalVectorConfig::default(),
            qdrant: QdrantConfig::default(),
            sqlite: SqliteConfig::default(),
            bm25: Bm25Config::default(),
            metadata_backend: MetadataBackend::Local,
            metadata_remote: MetadataRemoteConfig::default(),
            fulltext_backend: FulltextBackend::Local,
            fulltext_remote: FulltextRemoteConfig::default(),
            allow_nonstandard_backends: false,
        }
    }
}

impl DatabaseConfig {
    /// Whether the local vector backend is active.
    pub fn is_local_vector(&self) -> bool {
        matches!(self.vector_backend, VectorBackend::Local)
    }

    /// Whether the local relation backend is active.
    pub fn is_local_metadata(&self) -> bool {
        self.metadata_backend.is_local()
    }

    /// Whether the local fulltext backend is active.
    pub fn is_local_fulltext(&self) -> bool {
        self.fulltext_backend.is_local()
    }

    /// Effective vector dimension for the active backend.
    pub fn vector_dimension(&self) -> usize {
        match self.vector_backend {
            VectorBackend::Local => self.vector_local.vector_size,
            VectorBackend::Qdrant => self.qdrant.vector_size,
        }
    }

    /// Official preset combinations.
    ///
    /// Supported presets are local metadata with any vector/fulltext
    /// combination, plus remote metadata with local fulltext and either
    /// vector branch. Other combinations require the advanced switch.
    pub fn validate_backend_combination(&self) -> ValidationResult {
        use crate::modules::VectorBackend as VB;
        if !self.metadata_backend.is_local()
            && let Err(e) = self.metadata_remote.validate_structured()
        {
            return Err(ConfigValidationError::invalid_field(
                "database.metadata_remote",
                format!("remote relation parameters are invalid: {e}"),
            ));
        }
        if !self.fulltext_backend.is_local()
            && let Err(e) = self.fulltext_remote.validate_structured()
        {
            return Err(ConfigValidationError::invalid_field(
                "database.fulltext_remote",
                format!("remote fulltext parameters are invalid: {e}"),
            ));
        }
        if !self.metadata_backend.is_local() && self.metadata_remote.url.is_none() {
            return Err(ConfigValidationError::missing_field(
                "database.metadata_remote.url",
            ));
        }
        if !self.fulltext_backend.is_local() && self.fulltext_remote.url.is_none() {
            return Err(ConfigValidationError::missing_field(
                "database.fulltext_remote.url",
            ));
        }
        if !self.fulltext_backend.is_local() && self.fulltext_remote.explicit_index_name().is_none()
        {
            return Err(ConfigValidationError::missing_field(
                "database.fulltext_remote.index_name",
            ));
        }
        let official = matches!(
            (
                &self.vector_backend,
                &self.metadata_backend,
                &self.fulltext_backend
            ),
            (VB::Local, MetadataBackend::Local, FulltextBackend::Local)
                | (VB::Qdrant, MetadataBackend::Local, FulltextBackend::Local)
                | (VB::Local, MetadataBackend::Local, FulltextBackend::Remote)
                | (VB::Qdrant, MetadataBackend::Local, FulltextBackend::Remote)
                | (VB::Local, MetadataBackend::Remote, FulltextBackend::Local)
                | (VB::Qdrant, MetadataBackend::Remote, FulltextBackend::Local)
        );
        if official || self.allow_nonstandard_backends {
            Ok(())
        } else {
            Err(ConfigValidationError::invalid_field(
                "database.vector_backend",
                "non-preset backend combination requires database.allow_nonstandard_backends = true; switching backends requires a full reindex and restart",
            ))
        }
    }
}

impl AppConfig {
    /// Balanced preset matching the default medium workload.
    pub fn balanced() -> Self {
        let mut config = Self::default();
        config.orchestrator.batch = crate::modules::BatchConfig::balanced_project();
        config.relation = RelationConfig::balanced();
        config
    }

    /// Memory-constrained preset for small build workers.
    pub fn low_memory() -> Self {
        let mut config = Self::default();
        config.orchestrator.batch = crate::modules::BatchConfig::low_memory();
        config.relation = RelationConfig::low_memory();
        config.symbol_resolution = SymbolResolutionConfig::low_memory();
        config.database.sqlite.cache_size = -8192;
        config.database.sqlite.mmap_size = 0;
        config.database.sqlite.max_project_clients = 2;
        config.database.bm25.index_manager.writer_memory_budget = 10_000_000;
        config.cache.chunk.max_bytes = 4 * 1024 * 1024;
        config.cache.query_result.max_entries = 200;
        config.cache.query_result.max_bytes = 8 * 1024 * 1024;
        config.cache.query_embedding.max_entries = 128;
        config.cache.query_embedding.max_bytes = 1024 * 1024;
        config.cache.engine.max_projects = 4;
        config.cache.engine.max_total_bytes = 128 * 1024 * 1024;
        config.metrics.memory.eviction_enabled = true;
        // Local vector residency: cold placement keeps idle file pages out
        // of RSS, and a per-collection byte budget derived from the effective
        // memory limit (1/8 of host or container limit, capped at 1 GiB)
        // bounds admission growth. The
        // budget is a single-collection quota; the project-cache cap above
        // bounds how many such collections can be open at once. Quantization
        // stays disabled here: its recall gate (quantized vs exact recall@10
        // on the same corpus) has not been recorded yet, so the preset must
        // not change the search path by default.
        let host_budget =
            crate::memory_profile::MemoryProfile::detect().low_memory_vector_budget_bytes();
        config.database.vector_local.memory_placement = crate::modules::MemoryPlacement::Cold;
        config.database.vector_local.auto_memory_budget = false;
        config.database.vector_local.memory_budget_bytes = host_budget;
        config
            .database
            .vector_local
            .storage_build_memory_budget_bytes = host_budget;
        config
    }

    /// High-throughput preset for dedicated indexing nodes.
    pub fn high_throughput() -> Self {
        let mut config = Self::default();
        config.orchestrator.batch = crate::modules::BatchConfig::high_throughput_project();
        config.relation = RelationConfig::high_throughput();
        config.symbol_resolution = SymbolResolutionConfig::high_throughput();
        config
    }

    /// Default embedding dimension implied by the configured default model.
    fn default_embedding_dimension(&self) -> Option<usize> {
        let key = if !self.embedder.default_model.trim().is_empty() {
            Some(self.embedder.default_model.clone())
        } else {
            self.llm.defaults.embedding.clone()
        };
        let key = key.filter(|k| !k.trim().is_empty())?;
        let model = self.llm.embedding_models.get(&key)?;
        if model.vector_dimension == 0 {
            return None;
        }
        Some(model.vector_dimension)
    }

    /// Active backend width must match the default embedding model width.
    fn validate_vector_dimension(&self) -> Option<ConfigValidationError> {
        let expected = self.default_embedding_dimension()?;
        let actual = self.database.vector_dimension();
        if expected == actual {
            return None;
        }
        Some(ConfigValidationError::invalid_field(
            "embedder.default_model",
            format!(
                "embedding dimension {expected} differs from active vector backend dimension {actual}; update vector_size and perform a full reindex",
            ),
        ))
    }
}

/// Explicit memory profile selectable in configuration or via `CCE_MEMORY_PRESET`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryPreset {
    /// Balanced default workload.
    #[default]
    Balanced,
    /// Memory-constrained build worker.
    LowMemory,
    /// Dedicated high-throughput indexing node.
    HighThroughput,
}

impl MemoryPreset {
    /// Parse a preset name from an environment variable.
    pub fn parse(value: &str) -> Result<Self, ConfigError> {
        match value.trim().to_lowercase().as_str() {
            "balanced" => Ok(Self::Balanced),
            "low_memory" => Ok(Self::LowMemory),
            "high_throughput" => Ok(Self::HighThroughput),
            other => Err(ConfigError::invalid_env_var(
                "CCE_MEMORY_PRESET",
                format!("unknown memory preset: {other}"),
            )),
        }
    }

    /// Overlay the preset's memory-related settings onto an existing config.
    ///
    /// Storage locations and credentials are preserved; capacity,
    /// concurrency, cache and reclamation sections are replaced wholesale,
    /// including values explicitly present in the configuration file. Only
    /// `CCE_*` environment overrides applied afterwards take precedence over
    /// the preset.
    pub fn apply(self, config: &mut AppConfig) {
        let preset = match self {
            Self::Balanced => AppConfig::balanced(),
            Self::LowMemory => AppConfig::low_memory(),
            Self::HighThroughput => AppConfig::high_throughput(),
        };
        config.orchestrator.batch = preset.orchestrator.batch;
        config.relation = preset.relation;
        config.symbol_resolution = preset.symbol_resolution;
        config.database.sqlite.cache_size = preset.database.sqlite.cache_size;
        config.database.sqlite.mmap_size = preset.database.sqlite.mmap_size;
        config.database.sqlite.temp_store = preset.database.sqlite.temp_store;
        config.database.sqlite.max_project_clients = preset.database.sqlite.max_project_clients;
        config.database.bm25.index_manager.writer_memory_budget =
            preset.database.bm25.index_manager.writer_memory_budget;
        // Only the low-memory preset carries vector residency settings;
        // balanced/high-throughput presets leave the operator's explicit
        // local-vector configuration untouched.
        if matches!(self, Self::LowMemory) {
            config.database.vector_local.memory_placement =
                preset.database.vector_local.memory_placement;
            config.database.vector_local.memory_budget_bytes =
                preset.database.vector_local.memory_budget_bytes;
            config.database.vector_local.auto_memory_budget =
                preset.database.vector_local.auto_memory_budget;
            config
                .database
                .vector_local
                .storage_build_memory_budget_bytes = preset
                .database
                .vector_local
                .storage_build_memory_budget_bytes;
        }
        config.cache = preset.cache;
        config.metrics.memory = preset.metrics.memory;
        config.memory_preset = Some(self);
    }
}

/// Global application configuration
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    /// Explicit memory profile applied during configuration loading.
    #[serde(default)]
    pub memory_preset: Option<MemoryPreset>,
    /// Server configuration
    #[serde(default)]
    pub server: ServerConfig,
    /// Database configuration
    #[serde(default)]
    pub database: DatabaseConfig,
    /// Embedder configuration (for vector embeddings)
    #[serde(default)]
    pub embedder: EmbedderConfig,
    /// LLM configuration (for chat/completion, used by summary enhancement)
    #[serde(default)]
    pub llm: LlmConfigSection,
    /// Scanner configuration
    #[serde(default)]
    pub scanner: ScannerConfig,
    /// Grouper configuration
    #[serde(default)]
    pub grouper: NestProcessorConfig,
    /// Logging configuration
    #[serde(default)]
    pub logger: LoggingConfig,
    /// Orchestrator configuration (includes indexer config)
    #[serde(default)]
    pub orchestrator: OrchestratorConfig,
    /// Relation configuration
    #[serde(default)]
    pub relation: RelationConfig,
    /// Symbol resolution configuration
    #[serde(default)]
    pub symbol_resolution: SymbolResolutionConfig,
    /// AST to NL configuration
    #[serde(default)]
    pub ast_to_nl: AstToNlConfig,
    /// License header filtering configuration
    #[serde(default)]
    pub license_header: LicenseHeaderConfig,
    /// Summary configuration
    #[serde(default)]
    pub summary: SummaryConfig,
    /// Export configuration
    #[serde(default)]
    pub export: ExportModuleConfig,
    /// Rerank configuration
    #[serde(default)]
    pub rerank: RerankConfig,
    /// Metrics configuration
    #[serde(default)]
    pub metrics: MetricsConfig,

    /// Plugin configuration
    #[serde(default)]
    pub plugins: crate::project::ProjectPluginConfig,
    /// Search configuration (search pipeline parameters)
    #[serde(default)]
    pub search: SearchModuleConfig,
    /// Unified cache configuration
    #[serde(default)]
    pub cache: GlobalCacheConfig,
    /// MCP server configuration (optional, disabled by default)
    #[serde(default)]
    pub mcp: McpConfig,
    /// Wiki context export configuration
    #[serde(default)]
    pub wiki: WikiExportConfig,
}

/// LLM configuration section
///
/// Unified provider and model configuration for all LLM services (embedding, chat, rerank).
/// API keys should be injected via environment variables (e.g., OPENAI_API_KEY).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LlmConfigSection {
    /// Whether LLM features are enabled
    #[serde(default)]
    pub enabled: bool,

    /// Provider registry - connection details indexed by provider ID
    #[serde(default)]
    pub providers: std::collections::HashMap<String, ProviderConfig>,

    /// Embedding model registry
    #[serde(default)]
    pub embedding_models: std::collections::HashMap<String, EmbeddingModelConfig>,

    /// Chat model registry
    #[serde(default)]
    pub chat_models: std::collections::HashMap<String, ChatModelConfig>,

    /// Rerank model registry
    #[serde(default)]
    pub rerank_models: std::collections::HashMap<String, RerankModelConfig>,

    /// Default model selections
    #[serde(default)]
    pub defaults: ModelDefaults,
}

/// Default model selections
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ModelDefaults {
    /// Default embedding model
    #[serde(default)]
    pub embedding: Option<String>,

    /// Default chat model
    #[serde(default)]
    pub chat: Option<String>,

    /// Default rerank model
    #[serde(default)]
    pub rerank: Option<String>,
}

/// Server configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    /// Server host
    pub host: String,
    /// Server port
    pub port: u16,
    /// Static frontend hosting (single-host bundle: one port for API + pages)
    pub frontend: FrontendConfig,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".to_string(),
            port: 9000,
            frontend: FrontendConfig::default(),
        }
    }
}

/// Static frontend hosting configuration.
///
/// Disabled by default so a pure-API deployment never serves files.
/// When enabled, the HTTP layer serves the static directory built by the
/// frontend (`frontend/build`) alongside the API on the same port. A
/// relative `dir` resolves against the server executable's directory,
/// matching the single-host bundle layout (`cce` next to `web/`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct FrontendConfig {
    /// Serve static files; false keeps the pure-API behavior
    pub enabled: bool,
    /// Static directory (absolute, or relative to the server executable)
    pub dir: String,
    /// Fallback page for extension-less paths (single-page application)
    pub index: String,
    /// Return the fallback page for unknown extension-less paths
    pub fallback: bool,
    /// Cache lifetime in seconds for immutable fingerprinted assets
    pub immutable_max_age_secs: u64,
}

impl Default for FrontendConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            dir: "web".to_string(),
            index: "index.html".to_string(),
            fallback: true,
            immutable_max_age_secs: 31_556_952,
        }
    }
}

impl FrontendConfig {
    /// Resolve the static directory against the server executable's
    /// directory. Relative paths follow this single base; the executable
    /// path is always available for a normally launched server.
    pub fn resolve_dir(&self) -> std::path::PathBuf {
        let raw = std::path::PathBuf::from(self.dir.trim());
        if raw.is_absolute() {
            return raw;
        }
        Self::exe_base().map(|base| base.join(&raw)).unwrap_or(raw)
    }

    /// Directory holding the server executable for relative static dirs.
    fn exe_base() -> Option<std::path::PathBuf> {
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|p| p.to_path_buf()))
    }

    /// Check the fallback page name stays inside the static directory.
    ///
    /// Only relative paths without parent references are accepted, so
    /// joining the name onto the static directory can never escape it.
    fn validated_index_name(&self) -> Result<&str, String> {
        let name = self.index.trim();
        if name.is_empty() {
            return Err("server.frontend.index must not be empty".to_string());
        }
        let path = std::path::Path::new(name);
        let escapes = path.is_absolute()
            || path.components().any(|c| {
                matches!(
                    c,
                    std::path::Component::Prefix(_)
                        | std::path::Component::RootDir
                        | std::path::Component::ParentDir
                )
            });
        if escapes {
            return Err(format!(
                "server.frontend.index '{name}' must be a relative path inside the static directory"
            ));
        }
        Ok(name)
    }

    /// Validate the static directory for serving.
    ///
    /// Returns the resolved directory when it exists, is readable, and
    /// holds the fallback page; otherwise explains which path is unusable.
    /// A relative directory without a resolvable executable base is
    /// rejected instead of silently falling back to another base.
    pub fn resolve_validated(&self) -> Result<std::path::PathBuf, String> {
        let raw = std::path::PathBuf::from(self.dir.trim());
        let dir = if raw.is_absolute() {
            raw
        } else {
            match Self::exe_base() {
                Some(base) => base.join(&raw),
                None => {
                    return Err(format!(
                        "cannot resolve relative static directory '{}': executable path is unavailable",
                        self.dir.trim()
                    ));
                }
            }
        };
        if !dir.is_dir() {
            return Err(format!("static directory is not usable: {}", dir.display()));
        }
        if std::fs::read_dir(&dir).is_err() {
            return Err(format!(
                "static directory is not readable: {}",
                dir.display()
            ));
        }
        if self.fallback {
            let index = self.validated_index_name()?;
            if !dir.join(index).is_file() {
                return Err(format!(
                    "fallback page '{index}' is missing in static directory {}",
                    dir.display()
                ));
            }
        }
        Ok(dir)
    }
}

impl ServerConfig {
    /// Whether the listener binds all network interfaces.
    ///
    /// Only the dev/intranet configuration opts into this explicitly; the
    /// code default is loopback so production never exposes the service by
    /// accident.
    pub fn is_wildcard_bind(&self) -> bool {
        let host = self.host.trim().to_lowercase();
        host == "0.0.0.0" || host == "::" || host == "[::]"
    }

    /// Reject a wildcard bind outside development environments.
    ///
    /// `environment` follows `CCE_ENV` (`dev` by default); values `prod` and
    /// `production` (case-insensitive) require an explicit loopback or site
    /// address instead of a wildcard.
    pub fn validate_for_environment(&self, environment: &str) -> ValidationResult {
        let env = environment.trim().to_lowercase();
        if (env == "prod" || env == "production") && self.is_wildcard_bind() {
            return Err(ConfigValidationError::invalid_field(
                "server.host",
                "wildcard bind (0.0.0.0 or ::) is not allowed in production; \
                 set an explicit loopback or site address",
            ));
        }
        Ok(())
    }
}

impl Validate for ServerConfig {
    fn validate_structured(&self) -> ValidationResult {
        let mut errors = Vec::new();

        if self.port == 0 {
            errors.push(ConfigValidationError::invalid_field(
                "port",
                "must be greater than 0",
            ));
        }
        if self.host.is_empty() {
            errors.push(ConfigValidationError::missing_field("host"));
        }
        if self.frontend.enabled {
            if self.frontend.dir.trim().is_empty() {
                errors.push(ConfigValidationError::invalid_field(
                    "server.frontend.dir",
                    "must not be empty when frontend hosting is enabled",
                ));
            }
            if self.frontend.fallback
                && let Err(reason) = self.frontend.validated_index_name()
            {
                errors.push(ConfigValidationError::invalid_field(
                    "server.frontend.index",
                    reason,
                ));
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(ConfigValidationError::multiple(errors))
        }
    }
}

impl Validate for AppConfig {
    fn validate_structured(&self) -> ValidationResult {
        let mut errors = Vec::new();

        if let Err(e) = self.server.validate_structured() {
            errors.push(e);
        }

        match self.database.vector_backend {
            crate::modules::VectorBackend::Local => {
                if let Err(e) = self.database.vector_local.validate_structured() {
                    errors.push(e);
                }
            }
            crate::modules::VectorBackend::Qdrant => {
                if let Err(e) = self.database.qdrant.validate_structured() {
                    errors.push(e);
                }
            }
        }
        if let Err(e) = self.database.validate_backend_combination() {
            errors.push(e);
        }

        if let Err(e) = self.embedder.validate_structured() {
            errors.push(e);
        }

        if let Some(e) = self.validate_vector_dimension() {
            errors.push(e);
        }

        for (provider_id, provider) in &self.llm.providers {
            if let Err(e) = provider.validate_structured() {
                errors.push(ConfigValidationError::dependency_conflict(format!(
                    "Provider '{}' validation failed: {}",
                    provider_id, e
                )));
            }
        }
        for (model_name, model) in &self.llm.embedding_models {
            let Some(token_estimation) = &model.token_estimation else {
                continue;
            };
            if let Err(reason) = token_estimation.validate_fields() {
                errors.push(ConfigValidationError::invalid_field(
                    format!("llm.embedding_models.{model_name}.token_estimation"),
                    reason,
                ));
            }
        }
        for (model_name, model) in &self.llm.chat_models {
            let Some(token_estimation) = &model.token_estimation else {
                continue;
            };
            if let Err(reason) = token_estimation.validate_fields() {
                errors.push(ConfigValidationError::invalid_field(
                    format!("llm.chat_models.{model_name}.token_estimation"),
                    reason,
                ));
            }
        }
        for (model_name, model) in &self.llm.rerank_models {
            if let Err(reason) = model.validate_fields() {
                errors.push(ConfigValidationError::invalid_field(
                    format!("llm.rerank_models.{model_name}"),
                    reason,
                ));
            }
        }

        if self.logger.output == LogOutput::File && self.logger.file.is_none() {
            errors.push(ConfigValidationError::invalid_field(
                "logger.file",
                "must be specified when output is 'file'",
            ));
        }

        if let Err(e) = self.orchestrator.batch.validate_structured() {
            errors.push(e);
        }
        if let Err(e) = self.orchestrator.hot_update.validate_structured() {
            errors.push(e);
        }

        if let Err(e) = self.ast_to_nl.validate_structured() {
            errors.push(e);
        }
        if let Err(e) = self.grouper.validate_structured() {
            errors.push(e);
        }
        if let Err(e) = self.relation.validate_structured() {
            errors.push(e);
        }
        if let Err(e) = self.wiki.validate_structured() {
            errors.push(e);
        }
        if let Err(e) = self.symbol_resolution.validate_structured() {
            errors.push(e);
        }
        if let Err(e) = self.search.validate_structured() {
            errors.push(e);
        }
        if let Err(e) = self.rerank.validate_structured() {
            errors.push(e);
        }
        if let Err(e) = self.mcp.validate_structured() {
            errors.push(e);
        }
        if let Err(e) = self.license_header.validate_structured() {
            errors.push(e);
        }
        if let Err(e) = self.cache.validate_structured() {
            errors.push(e);
        }

        if let Err(e) = self.metrics.aggregation.validate_metrics_aggregation() {
            errors.push(e);
        }
        if let Err(e) = self.metrics.validate_metrics_probe() {
            errors.push(e);
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(ConfigValidationError::multiple(errors))
        }
    }
}

/// Configured steady-state anonymous-memory budgets across resident
/// components. Values are quotas derived from configuration, not
/// measurements.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemoryBudgetSummary {
    /// Effective process memory limit when detectable (host total or
    /// container cgroup limit, whichever is smaller).
    pub limit_bytes: Option<u64>,
    /// Accounted bytes of chunk and query result caches across resident
    /// projects, after the engine total-budget scaling.
    pub cache_bytes: u64,
    /// SQLite per-connection page caches across resident project clients.
    pub sqlite_cache_bytes: u64,
    /// Local vector collection admission budget (0 when remote or unbounded).
    pub vector_budget_bytes: u64,
    /// Relation shard LRU budget across resident projects and snapshot copies.
    pub relation_shard_bytes: u64,
    /// Local BM25 writer heap budget when the local fulltext backend is
    /// active and BM25 is enabled.
    pub bm25_writer_bytes: u64,
    /// Components whose configured budget is unbounded (0 = unlimited).
    pub unbounded_components: Vec<&'static str>,
}

impl MemoryBudgetSummary {
    /// Sum of the identified steady-state component budgets.
    pub fn total_bytes(&self) -> u64 {
        self.cache_bytes
            .saturating_add(self.sqlite_cache_bytes)
            .saturating_add(self.vector_budget_bytes)
            .saturating_add(self.relation_shard_bytes)
            .saturating_add(self.bm25_writer_bytes)
    }

    /// Whether the summed component budgets exceed the effective memory
    /// limit.
    pub fn exceeds_limit(&self) -> bool {
        self.limit_bytes
            .is_some_and(|limit| limit > 0 && self.total_bytes() > limit)
    }
}

/// Convert a SQLite `cache_size` pragma value to bytes.
///
/// Negative values are KiB, positive values are pages (SQLite's default
/// page size is 4 KiB).
fn sqlite_cache_bytes(cache_size: i32) -> u64 {
    let magnitude = cache_size.unsigned_abs() as u64;
    if cache_size < 0 {
        magnitude.saturating_mul(1024)
    } else {
        magnitude.saturating_mul(4096)
    }
}

impl AppConfig {
    /// Runtime environment name driving environment-sensitive validation.
    ///
    /// Read from `CCE_ENV` (`dev` when unset). Production deployments set
    /// `CCE_ENV=prod` (or `production`).
    pub fn runtime_environment() -> String {
        match std::env::var("CCE_ENV") {
            Ok(env) if !env.trim().is_empty() => env.trim().to_string(),
            _ => "dev".to_string(),
        }
    }

    /// Environment-sensitive validation (currently the server bind rule).
    ///
    /// Structural validation stays in [`Validate::validate_structured`];
    /// this adds the deployment safeguard that a wildcard bind is only
    /// acceptable in non-production environments.
    pub fn validate_for_current_environment(&self) -> ValidationResult {
        self.server
            .validate_for_environment(&Self::runtime_environment())
    }

    /// Summarize configured anonymous-memory quotas across resident components.
    ///
    /// The engine applies the cache budget as a shared per-project quota, the
    /// SQLite client caches page data per resident project client, the local
    /// vector engine enforces its own collection quota, and relation shard
    /// LRUs materialize per snapshot copy. Comparing the sum with the
    /// effective memory limit surfaces configurations whose soft quotas
    /// cannot fit together before a long run reaches them.
    pub fn memory_budget_summary(&self) -> MemoryBudgetSummary {
        let mut unbounded_components = Vec::new();
        let limit_bytes = cce_utils::memory_limit_bytes();

        let engine = &self.cache.engine;
        let raw_chunk = self.cache.chunk.max_bytes as u64;
        let raw_query = self.cache.query_result.max_bytes;
        let raw_relation_shard = self.relation.shard.shard_lru_bytes;
        let scale = engine.scale_for_project_caches(raw_chunk, raw_query, raw_relation_shard);
        let scaled_project = |raw: u64| (raw as f64 * scale) as u64;
        let project_factor = if engine.max_projects == 0 {
            unbounded_components.push("cache.engine.max_projects");
            1
        } else {
            engine.max_projects as u64
        };
        let cache_bytes = scaled_project(raw_chunk)
            .saturating_add(scaled_project(raw_query))
            .saturating_mul(project_factor);
        // Published relation snapshots are materialized by both the runtime
        // and the base cache, so the configured shard LRU has two resident
        // instances per project.
        let relation_shard_bytes = scaled_project(raw_relation_shard)
            .saturating_mul(project_factor)
            .saturating_mul(crate::modules::cache::RELATION_SNAPSHOT_COPIES);

        let sqlite = &self.database.sqlite;
        let connection_cache_bytes = sqlite_cache_bytes(sqlite.cache_size)
            .saturating_add(sqlite_cache_bytes(sqlite.read_cache_size));
        let sqlite_projects = if sqlite.max_project_clients == 0 {
            unbounded_components.push("database.sqlite.max_project_clients");
            1
        } else {
            sqlite.max_project_clients as u64
        };
        let sqlite_cache_bytes = connection_cache_bytes.saturating_mul(sqlite_projects);

        let vector_budget_bytes = if self.database.is_local_vector() {
            let budget = self.database.vector_local.memory_budget_bytes;
            if budget == 0 {
                unbounded_components.push("database.vector_local.memory_budget_bytes");
            }
            budget
        } else {
            0
        };

        let bm25_writer_bytes = if self.database.is_local_fulltext() && self.database.bm25.enabled {
            self.database.bm25.index_manager.writer_memory_budget as u64
        } else {
            0
        };

        MemoryBudgetSummary {
            limit_bytes,
            cache_bytes,
            sqlite_cache_bytes,
            vector_budget_bytes,
            relation_shard_bytes,
            bm25_writer_bytes,
            unbounded_components,
        }
    }

    /// Resolve memory budgets from the effective memory limit.
    ///
    /// Scales the per-project cache budgets (relation shard counted at its
    /// two resident materializations) and derives the local vector byte
    /// budgets when auto derivation is enabled. Runs once at engine
    /// assembly after dependency resolution; explicit positive budgets stay
    /// untouched and a missing limit leaves automatic derivations disabled.
    pub fn resolve_memory_budgets(&mut self) {
        self.resolve_memory_budgets_with_limit(cce_utils::memory_limit_bytes());
    }

    /// Deterministic counterpart of [`Self::resolve_memory_budgets`] with an
    /// explicit effective limit.
    pub fn resolve_memory_budgets_with_limit(&mut self, limit_bytes: Option<u64>) {
        let profile = crate::memory_profile::MemoryProfile::from_limit(limit_bytes);
        let scale = self.cache.engine.scale_for_project_caches(
            self.cache.chunk.max_bytes as u64,
            self.cache.query_result.max_bytes,
            self.relation.shard.shard_lru_bytes,
        );
        if scale < 1.0 {
            self.cache.chunk.max_bytes =
                ((self.cache.chunk.max_bytes as f64 * scale) as usize).max(1);
            self.cache.query_result.max_bytes =
                (self.cache.query_result.max_bytes as f64 * scale) as u64;
            self.relation.shard.shard_lru_bytes =
                (self.relation.shard.shard_lru_bytes as f64 * scale) as u64;
        }
        if self.database.is_local_vector() && self.database.vector_local.auto_memory_budget {
            let local = &mut self.database.vector_local;
            if local.memory_budget_bytes == 0 {
                let budget = profile.local_vector_budget_bytes();
                if budget > 0 {
                    local.memory_budget_bytes = budget;
                    tracing::info!(
                        budget_bytes = budget,
                        limit_bytes = ?profile.limit_bytes(),
                        "derived local vector collection budget from the effective memory limit"
                    );
                }
            }
            if local.storage_build_memory_budget_bytes == 0 {
                let budget = profile.local_vector_build_budget_bytes();
                if budget > 0 {
                    local.storage_build_memory_budget_bytes = budget;
                    tracing::info!(
                        budget_bytes = budget,
                        limit_bytes = ?profile.limit_bytes(),
                        "derived local vector build budget from the effective memory limit"
                    );
                }
            }
        }
    }

    /// Validate configuration dependencies
    ///
    /// Returns a list of warnings for configuration issues where
    /// features are enabled but their dependencies are not.
    pub fn validate_dependencies(&self) -> Vec<ConfigWarning> {
        use crate::validation::{
            DependencyParams, validate_all_dependencies, validate_provider_rate_limit_conflicts,
        };

        let mut warnings = validate_provider_rate_limit_conflicts(&self.llm.providers);

        let params = DependencyParams {
            export_include_summary: self.export.include_summary,
            export_enable_relation_enhancement: self.export.enable_relation_enhancement,
            indexer_store_summaries: self.orchestrator.indexer.store_summaries,
            indexer_build_relations: self.orchestrator.indexer.build_relations,
            indexer_store_vectors: self.orchestrator.indexer.store_vectors,
            indexer_store_bm25: self.orchestrator.indexer.store_bm25,
            qdrant_enabled: self.database.qdrant.enabled,
            bm25_enabled: self.database.bm25.enabled,
            vector_backend: self.database.vector_backend,
            metadata_backend: self.database.metadata_backend,
            fulltext_backend: self.database.fulltext_backend,
            allow_nonstandard_backends: self.database.allow_nonstandard_backends,
            relation_index_enabled: self.relation.index.enabled,
            llm_enabled: self.llm.enabled,
            has_llm_provider: !self.llm.providers.is_empty(),
            has_chat_model: self
                .llm
                .defaults
                .chat
                .as_ref()
                .is_some_and(|chat_model| self.llm.chat_models.contains_key(chat_model)),
        };

        warnings.extend(validate_all_dependencies(&params));
        warnings
    }

    /// Resolve configuration dependencies by auto-enabling required features
    ///
    /// This method modifies the configuration in-place to ensure that
    /// all feature dependencies are satisfied.
    ///
    /// Returns a list of info messages for auto-enabled features.
    pub fn resolve_dependencies(&mut self) -> Vec<ConfigWarning> {
        use crate::validation::{
            resolve_export_dependencies, resolve_relation_dependencies,
            resolve_storage_dependencies_with_backend,
        };

        let mut infos = Vec::new();

        infos.extend(resolve_export_dependencies(
            self.export.include_summary,
            self.export.enable_relation_enhancement,
            &mut self.orchestrator.indexer.store_summaries,
            &mut self.orchestrator.indexer.build_relations,
            &mut self.relation.index.enabled,
        ));

        infos.extend(resolve_storage_dependencies_with_backend(
            self.orchestrator.indexer.store_vectors,
            self.orchestrator.indexer.store_bm25,
            &mut self.database.qdrant.enabled,
            &mut self.database.bm25.enabled,
            self.database.vector_backend,
        ));

        infos.extend(resolve_relation_dependencies(
            self.orchestrator.indexer.build_relations,
            &mut self.relation.index.enabled,
        ));

        // Local LLM providers commonly have no upstream rate limit. When the
        // operator leaves the default limit in place, treat it as "unlimited"
        // so local services are not throttled by a cloud-oriented default.
        for provider in self.llm.providers.values_mut() {
            if provider.provider_type.is_local() && provider.rate_limit == 600 {
                provider.rate_limit = 0;
            }
        }

        infos
    }

    /// Validate and resolve dependencies
    ///
    /// This method first validates the configuration and logs warnings,
    /// then resolves dependencies by auto-enabling required features.
    ///
    /// Returns all warnings and info messages.
    pub fn validate_and_resolve_dependencies(&mut self) -> Vec<ConfigWarning> {
        let warnings = self.validate_dependencies();

        for warning in &warnings {
            tracing::warn!("{}", warning.to_log_message());
        }

        let infos = self.resolve_dependencies();

        for info in &infos {
            tracing::info!("{}", info.to_log_message());
        }

        let mut all_messages = warnings;
        all_messages.extend(infos);
        all_messages
    }
}
