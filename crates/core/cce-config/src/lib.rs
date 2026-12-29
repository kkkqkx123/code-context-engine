//! Configuration system for the code context engine

pub mod env_loader;
pub mod global;
pub mod loader;
pub mod memory_profile;
pub mod merge;
pub mod modules;
pub mod project;
pub mod project_registry;
pub mod serde_helpers;
pub mod settings;
pub mod validation;

pub use global::{
    AppConfig, DatabaseConfig, FrontendConfig, LogFormat, LogLevel, LogOutput, LoggingConfig,
    MemoryBudgetSummary, MemoryPreset, ServerConfig, SqliteConfig, SqliteSyncMode, SqliteTempStore,
};
pub use loader::ConfigLoader;
pub use memory_profile::MemoryProfile;
pub use project::{
    ProjectAppConfig, ProjectEmbedderConfig, ProjectLlmConfig, ProjectOrchestratorConfig,
};
pub use settings::Settings;
pub use validation::{
    ConfigWarning, DependencyParams, Validate, WarningSeverity, validate_all_dependencies,
};

pub use modules::{
    AstToNlConfig, BatchConfig, Bm25Config, Bm25GeneratorConfig, ChunkingConfig, DebounceConfig,
    EmbedderConfig, EmbeddingGeneratorConfig, ExternalDepsMode, FileWatchConfig, GlossaryScope,
    HotUpdateConfig, IndexConfig, IndexerConfig, LicenseHeaderConfig, LicenseHeaderRule,
    NestProcessorConfig, OrchestratorConfig, PreprocessorConfig, QdrantConfig,
    RelationBuilderParams, RelationConfig, RerankConfig, ScannerConfig, SemanticIndexConfig,
    SummaryConfig, SummaryGenerationStrategy, SymbolResolutionConfig, WikiCommunityConfig,
    WikiExportConfig, default_embed_input_token_limit,
};

pub use project_registry::{ProjectEntry, ProjectMetadata, ProjectScope, RegistryError};
