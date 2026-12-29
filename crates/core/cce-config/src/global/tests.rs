use super::*;
use crate::loader::ConfigLoader;
use crate::modules::ServiceType;
use crate::project::ProjectAppConfig;

#[test]
fn test_default_config() {
    let config = AppConfig::default();
    assert_eq!(config.server.host, "127.0.0.1");
    assert_eq!(config.server.port, 9000);
    assert_eq!(config.database.sqlite.path, "metadata.db");
    assert_eq!(config.logger.level, LogLevel::Info);
    assert!(!config.rerank.enabled);
    assert_eq!(config.rerank.model, "gpt-4o-mini");
    assert_eq!(config.rerank.max_candidates, 50);
}

#[test]
fn test_wildcard_bind_allowed_in_dev_rejected_in_prod() {
    let mut config = AppConfig::default();
    config.server.host = "0.0.0.0".to_string();
    assert!(config.server.validate_for_environment("dev").is_ok());
    assert!(config.server.validate_for_environment("prod").is_err());
    assert!(
        config
            .server
            .validate_for_environment("production")
            .is_err()
    );
    config.server.host = "127.0.0.1".to_string();
    assert!(config.server.validate_for_environment("prod").is_ok());
}

#[test]
fn test_config_serialization() {
    let config = AppConfig::default();
    let toml_str = toml::to_string_pretty(&config).expect("Failed to serialize");
    let deserialized: AppConfig = toml::from_str(&toml_str).expect("Failed to deserialize");
    assert_eq!(config.server.host, deserialized.server.host);
    assert_eq!(config.rerank.enabled, deserialized.rerank.enabled);
    assert_eq!(config.rerank.model, deserialized.rerank.model);
    assert_eq!(
        config.rerank.max_candidates,
        deserialized.rerank.max_candidates
    );
}

#[test]
fn test_validate_allows_remote_provider_without_api_key() {
    let mut config = AppConfig::default();
    config.embedder.default_model = "dummy-model".to_string();
    config.llm.providers.insert(
        "openai".to_string(),
        ProviderConfig {
            id: "openai".to_string(),
            name: "OpenAI".to_string(),
            enabled: true,
            provider_type: cce_types::llm::ProviderType::Remote,
            api_keys: Vec::new(),
            base_url: "https://api.openai.com/v1".to_string(),
            endpoints: std::collections::HashMap::new(),
            timeout_secs: 30,
            max_retries: 3,
            retry_delay_ms: 1000,
            rate_limit: 60,
            circuit_breaker: crate::modules::CircuitBreakerConfig::default(),
            proxy_url: None,
            no_proxy: Vec::new(),
            extra_headers: std::collections::HashMap::new(),
            api_key_file: None,
            compat: None,
            identity: None,
            transport: None,
            env: None,
        },
    );

    assert!(config.validate_structured().is_ok());
}

#[test]
fn test_validate_rejects_provider_with_empty_base_url() {
    let mut config = AppConfig::default();
    config.embedder.default_model = "dummy-model".to_string();
    config.llm.providers.insert(
        "openai".to_string(),
        ProviderConfig {
            id: "openai".to_string(),
            name: "OpenAI".to_string(),
            enabled: true,
            provider_type: cce_types::llm::ProviderType::Remote,
            api_keys: vec!["key".to_string()],
            base_url: String::new(),
            endpoints: std::collections::HashMap::new(),
            timeout_secs: 30,
            max_retries: 3,
            retry_delay_ms: 1000,
            rate_limit: 60,
            circuit_breaker: crate::modules::CircuitBreakerConfig::default(),
            proxy_url: None,
            no_proxy: Vec::new(),
            extra_headers: std::collections::HashMap::new(),
            api_key_file: None,
            compat: None,
            identity: None,
            transport: None,
            env: None,
        },
    );

    let err = config
        .validate_structured()
        .expect_err("should reject empty base_url");
    assert!(err.to_string().contains("empty base_url"));
}

#[test]
fn test_validate_dependencies_no_warnings() {
    let mut config = AppConfig::default();
    config.database.bm25.enabled = true;
    // Local backend is default; an enabled Qdrant flag would be reported
    // as ignored, so turn it off for a fully consistent config.
    config.database.qdrant.enabled = false;

    let warnings = config.validate_dependencies();
    assert!(warnings.is_empty());
}

#[test]
fn test_validate_dependencies_local_backend_qdrant_notice() {
    let mut config = AppConfig::default();
    // The indexer stores BM25 by default, so the backend has to be enabled to
    // keep this case focused on the local-backend notice; enabling it is what
    // dependency resolution would do anyway.
    config.database.bm25.enabled = true;
    assert!(config.database.is_local_vector());

    let warnings = config.validate_dependencies();
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].field, "database.vector_backend");
}

#[test]
fn test_validate_dependencies_summary_warning() {
    let mut config = AppConfig::default();
    config.database.bm25.enabled = true;
    config.export.include_summary = true;
    config.orchestrator.indexer.store_summaries = false;

    let warnings = config.validate_dependencies();
    assert_eq!(warnings.len(), 2);
    assert_eq!(warnings[0].field, "export.include_summary");
    assert_eq!(warnings[1].field, "database.vector_backend");
}

#[test]
fn test_validate_dependencies_relation_warnings() {
    let mut config = AppConfig::default();
    config.database.bm25.enabled = true;
    config.export.enable_relation_enhancement = true;
    config.relation.index.enabled = false;
    config.orchestrator.indexer.build_relations = false;

    let warnings = config.validate_dependencies();
    assert_eq!(warnings.len(), 3);
}

#[test]
fn test_resolve_dependencies_auto_enable() {
    let mut config = AppConfig::default();
    config.database.bm25.enabled = true;
    config.export.include_summary = true;
    config.export.enable_relation_enhancement = true;
    config.orchestrator.indexer.store_summaries = false;
    config.orchestrator.indexer.build_relations = false;
    config.relation.index.enabled = false;

    let infos = config.resolve_dependencies();

    assert_eq!(infos.len(), 3);
    assert!(config.orchestrator.indexer.store_summaries);
    assert!(config.orchestrator.indexer.build_relations);
    assert!(config.relation.index.enabled);
}

#[test]
fn test_resolve_dependencies_unlimits_local_default_rate_limit() {
    let mut config = AppConfig::default();
    let provider = crate::modules::ProviderConfig {
        provider_type: cce_types::llm::ProviderType::Local,
        rate_limit: 600,
        ..crate::modules::ProviderConfig::default()
    };
    config.llm.providers.insert("local".to_string(), provider);

    config.resolve_dependencies();

    let resolved = config
        .llm
        .providers
        .get("local")
        .expect("local provider remains registered");
    assert_eq!(resolved.rate_limit, 0);
}

#[test]
fn test_validate_and_resolve_dependencies() {
    let mut config = AppConfig::default();
    config.database.bm25.enabled = true;
    config.export.include_summary = true;
    config.export.enable_relation_enhancement = true;
    config.orchestrator.indexer.store_summaries = false;
    config.orchestrator.indexer.build_relations = false;
    config.relation.index.enabled = false;

    let messages = config.validate_and_resolve_dependencies();

    assert_eq!(messages.len(), 7);
    assert!(config.orchestrator.indexer.store_summaries);
    assert!(config.orchestrator.indexer.build_relations);
    assert!(config.relation.index.enabled);
}

#[test]
fn test_merge_with_project_empty() {
    let global = AppConfig::default();
    let project = ProjectAppConfig::default();
    let merged = global.merge_with_project(&project);

    assert_eq!(merged.server.host, global.server.host);
    assert_eq!(
        merged.scanner.follow_symlinks,
        global.scanner.follow_symlinks
    );
}

#[test]
fn test_merge_with_project_checkpoint_ttl() {
    let global = AppConfig::default();
    assert_eq!(global.orchestrator.checkpoint_ttl_seconds, 86400);

    let project = ProjectAppConfig {
        orchestrator: Some(crate::ProjectOrchestratorConfig {
            checkpoint_ttl_seconds: Some(7200),
            ..Default::default()
        }),
        ..Default::default()
    };

    let merged = global.merge_with_project(&project);
    assert_eq!(merged.orchestrator.checkpoint_ttl_seconds, 7200);

    let untouched = global.merge_with_project(&ProjectAppConfig::default());
    assert_eq!(untouched.orchestrator.checkpoint_ttl_seconds, 86400);
}

#[test]
fn test_merge_with_project_scanner() {
    use crate::project::ProjectScannerPatch;

    let global = AppConfig::default();
    let project = ProjectAppConfig {
        scanner: Some(ProjectScannerPatch {
            respect_gitignore: Some(false),
            ..Default::default()
        }),
        ..Default::default()
    };

    let merged = global.merge_with_project(&project);

    assert!(!merged.scanner.respect_gitignore);
    assert_eq!(merged.server.host, global.server.host);
    assert_eq!(merged.database.sqlite.path, global.database.sqlite.path);
}

#[test]
fn test_merge_with_project_preserves_sensitive() {
    let mut global = AppConfig::default();
    use std::collections::HashMap;
    let mut providers = HashMap::new();
    providers.insert(
        "openai".to_string(),
        crate::modules::ProviderConfig {
            id: "openai".to_string(),
            name: "OpenAI".to_string(),
            base_url: "https://api.example.com".to_string(),
            api_keys: vec!["secret-key".to_string()],
            ..Default::default()
        },
    );
    global.llm.providers = providers;

    let project = ProjectAppConfig {
        scanner: Some(crate::project::ProjectScannerPatch::default()),
        ..Default::default()
    };

    let merged = global.merge_with_project(&project);

    let provider = merged.llm.providers.get("openai").unwrap();
    assert_eq!(provider.base_url, "https://api.example.com");
    assert_eq!(provider.api_keys, vec!["secret-key".to_string()]);
}

#[test]
fn test_merge_with_project_embedder_model() {
    use crate::ProjectEmbedderConfig;
    use std::collections::HashMap;

    let mut global = AppConfig::default();
    global.embedder.default_model = "all-MiniLM-L6-v2".to_string();

    let mut providers = HashMap::new();
    providers.insert(
        "openai".to_string(),
        crate::modules::ProviderConfig {
            id: "openai".to_string(),
            name: "OpenAI".to_string(),
            base_url: "https://api.example.com".to_string(),
            api_keys: vec![],
            ..Default::default()
        },
    );
    global.llm.providers = providers;

    let mut models = HashMap::new();
    models.insert(
        "all-MiniLM-L6-v2".to_string(),
        crate::modules::EmbeddingModelConfig {
            provider_id: "openai".to_string(),
            model: "all-MiniLM-L6-v2".to_string(),
            vector_dimension: 384,
            ..Default::default()
        },
    );
    global.llm.embedding_models = models;

    let project = ProjectAppConfig {
        embedder: Some(ProjectEmbedderConfig {
            model: Some("bge-m3".to_string()),
        }),
        ..Default::default()
    };

    let merged = global.merge_with_project(&project);

    assert_eq!(merged.embedder.default_model, "bge-m3");
    let provider = merged.llm.providers.get("openai").unwrap();
    assert_eq!(provider.base_url, "https://api.example.com");
}

#[test]
fn test_merge_with_project_llm_models() {
    use crate::ProjectLlmConfig;

    let mut global = AppConfig::default();
    global.llm.defaults.chat = Some("gpt-3.5-turbo".to_string());
    global.llm.defaults.rerank = Some("cross-encoder-base".to_string());
    global.rerank.enabled = false;
    global.rerank.max_candidates = 50;

    let project = ProjectAppConfig {
        llm: Some(ProjectLlmConfig {
            chat_model: Some("gpt-4o".to_string()),
            rerank_model: Some("gpt-4o-mini-rerank".to_string()),
            enable_rerank: Some(true),
            rerank_max_candidates: Some(30),
        }),
        ..Default::default()
    };

    let merged = global.merge_with_project(&project);

    assert_eq!(merged.llm.defaults.chat, Some("gpt-4o".to_string()));
    assert_eq!(
        merged.llm.defaults.rerank,
        Some("gpt-4o-mini-rerank".to_string())
    );
    assert!(merged.rerank.enabled);
    assert_eq!(merged.rerank.max_candidates, 30);
}

#[test]
fn test_merge_with_project_storage_qdrant_preset() {
    use crate::modules::storage::CollectionPreset;
    use crate::project::{ProjectQdrantConfig, ProjectStorageConfig};

    let mut global = AppConfig::default();
    global.database.qdrant.preset = CollectionPreset::Medium;

    let project = ProjectAppConfig {
        storage: Some(ProjectStorageConfig {
            qdrant: Some(ProjectQdrantConfig {
                preset: Some(CollectionPreset::Large),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };

    let merged = global.merge_with_project(&project);

    assert_eq!(merged.database.qdrant.preset, CollectionPreset::Large);
}

#[test]
fn test_merge_with_project_storage_bm25() {
    use crate::project::{ProjectBm25Config, ProjectStorageConfig};

    let mut global = AppConfig::default();
    global.database.bm25.enabled = false;

    let project = ProjectAppConfig {
        storage: Some(ProjectStorageConfig {
            bm25: Some(ProjectBm25Config {
                enabled: Some(true),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };

    let merged = global.merge_with_project(&project);

    assert!(merged.database.bm25.enabled);
}

#[test]
fn test_merge_with_project_storage_full_config() {
    use crate::modules::storage::{Bm25AlgorithmConfig, CollectionPreset};
    use crate::project::*;

    let mut global = AppConfig::default();
    global.database.qdrant.preset = CollectionPreset::Medium;
    global.database.bm25.enabled = false;

    let project = ProjectAppConfig {
        storage: Some(ProjectStorageConfig {
            qdrant: Some(ProjectQdrantConfig {
                preset: Some(CollectionPreset::Large),
                hnsw: Some(HnswConfigOverride {
                    m: Some(64),
                    ef_construct: Some(512),
                    on_disk: Some(true),
                    payload_m: Some(64),
                    inline_storage: Some(true),
                }),
                quantization: Some(QuantizationConfig::Scalar(
                    crate::modules::storage::ScalarQuantizationConfig {
                        quant_type: "int8".to_string(),
                        quantile: 0.99,
                        always_ram: false,
                    },
                )),
                ..Default::default()
            }),
            bm25: Some(ProjectBm25Config {
                enabled: Some(true),
                algorithm: Some(Bm25AlgorithmConfig { k1: 2.0, b: 0.3 }),
            }),
            vector_local: None,
            index_manager: None,
        }),
        ..Default::default()
    };

    let merged = global.merge_with_project(&project);

    assert_eq!(merged.database.qdrant.preset, CollectionPreset::Large);

    let hnsw = merged.database.qdrant.hnsw.expect("hnsw resolved");
    assert_eq!(hnsw.m, 64);
    assert_eq!(hnsw.ef_construct, 512);
    assert_eq!(hnsw.inline_storage, Some(true));
    let quant = merged
        .database
        .qdrant
        .quantization
        .expect("quantization resolved");
    assert!(matches!(
        quant,
        crate::modules::storage::QuantizationConfig::Scalar(_)
    ));

    assert!(merged.database.bm25.enabled);
    assert_eq!(merged.database.bm25.algorithm.k1, 2.0);
}

#[test]
fn test_merge_with_project_local_vector_patch() {
    use crate::modules::storage::{MemoryPlacement, QuantizationConfig};
    use crate::project::{ProjectLocalVectorConfig, ProjectStorageConfig};

    let global = AppConfig::default();
    let project = ProjectAppConfig {
        storage: Some(ProjectStorageConfig {
            vector_local: Some(ProjectLocalVectorConfig {
                memory_placement: Some(MemoryPlacement::Cold),
                memory_budget_bytes: Some(64 * 1024 * 1024),
                storage_build_memory_budget_bytes: Some(32 * 1024 * 1024),
                quantization: Some(QuantizationConfig::Binary),
                quantization_oversampling: Some(3.0),
                hnsw_max_indexing_threads: Some(4),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };

    let merged = global.merge_with_project(&project);
    let local = &merged.database.vector_local;
    assert_eq!(local.memory_placement, MemoryPlacement::Cold);
    assert_eq!(local.memory_budget_bytes, 64 * 1024 * 1024);
    assert_eq!(local.storage_build_memory_budget_bytes, 32 * 1024 * 1024);
    assert_eq!(local.quantization, QuantizationConfig::Binary);
    assert_eq!(local.quantization_oversampling, Some(3.0));
    assert_eq!(local.hnsw_max_indexing_threads, Some(4));
    // Unpatched fields keep the global values.
    assert_eq!(local.vector_size, global.database.vector_local.vector_size);
    assert!(local.validate_structured().is_ok());
}

#[test]
fn test_merge_qdrant_partial_patch_preserves_base() {
    use crate::modules::storage::{CollectionPreset, HnswConfig, QuantizationConfig};
    use crate::project::{HnswConfigOverride, ProjectQdrantConfig, ProjectStorageConfig};

    let mut global = AppConfig::default();
    global.database.qdrant.preset = CollectionPreset::Medium;
    global.database.qdrant.hnsw = Some(HnswConfig {
        m: 32,
        ef_construct: 256,
        on_disk: true,
        payload_m: Some(32),
        inline_storage: Some(true),
    });

    let project = ProjectAppConfig {
        storage: Some(ProjectStorageConfig {
            qdrant: Some(ProjectQdrantConfig {
                hnsw: Some(HnswConfigOverride {
                    m: Some(48),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };

    let merged = global.merge_with_project(&project);

    let hnsw = merged.database.qdrant.hnsw.expect("hnsw resolved");
    assert_eq!(hnsw.m, 48, "patch field overridden");
    assert_eq!(hnsw.ef_construct, 256, "unpatched field preserved");
    assert_eq!(hnsw.inline_storage, Some(true), "unpatched field preserved");

    global.database.qdrant.quantization = Some(QuantizationConfig::Scalar(Default::default()));
    let merged = global.merge_with_project(&project);
    assert!(matches!(
        merged.database.qdrant.quantization,
        Some(QuantizationConfig::Scalar(_))
    ));
}

fn config_with_provider_and_models() -> AppConfig {
    let mut config = AppConfig::default();
    config.llm.providers.insert(
        "mock-provider".to_string(),
        ProviderConfig {
            id: "mock-provider".to_string(),
            name: "Mock".to_string(),
            base_url: "https://api.mock.example.com/v1".to_string(),
            api_keys: vec!["test-key".to_string()],
            endpoints: std::collections::HashMap::from([
                (ServiceType::Chat, "custom/chat".to_string()),
                (ServiceType::Rerank, "custom/rerank".to_string()),
            ]),
            ..ProviderConfig::default()
        },
    );

    config.llm.embedding_models.insert(
        "emb-model".to_string(),
        EmbeddingModelConfig {
            provider_id: "mock-provider".to_string(),
            model: "bge-m3".to_string(),
            vector_dimension: 1024,
            ..EmbeddingModelConfig::default()
        },
    );

    config.llm.chat_models.insert(
        "chat-model".to_string(),
        ChatModelConfig {
            provider_id: "mock-provider".to_string(),
            model: "Qwen/Qwen3.5-4B".to_string(),
            temperature: 0.2,
            max_tokens: 4096,
            max_input_tokens: 8192,
            extra_params: std::collections::HashMap::from([(
                "extra".to_string(),
                serde_json::json!("value"),
            )]),
            ..ChatModelConfig::default()
        },
    );

    config.llm.rerank_models.insert(
        "rerank-model".to_string(),
        RerankModelConfig {
            provider_id: "mock-provider".to_string(),
            model: "BAAI/bge-reranker-v2-m3".to_string(),
            mode: crate::modules::RerankMode::CrossEncoder,
            proxy_url: None,
            ..Default::default()
        },
    );
    config
}

#[test]
fn test_resolve_llm_connection_honors_endpoint_overrides() {
    let config = config_with_provider_and_models();

    let chat = config
        .resolve_llm_connection("chat-model", ServiceType::Chat)
        .expect("chat resolution must succeed");
    assert_eq!(chat.provider_id, "mock-provider");
    assert_eq!(chat.base_url, "https://api.mock.example.com/v1");
    assert_eq!(chat.endpoint_path, "custom/chat");
    assert_eq!(chat.api_keys, vec!["test-key".to_string()]);
    assert_eq!(
        chat.extra_params.get("extra"),
        Some(&serde_json::json!("value")),
        "chat model extra_params must flow into the connection"
    );

    let rerank = config
        .resolve_llm_connection("rerank-model", ServiceType::Rerank)
        .expect("rerank resolution must succeed");
    assert_eq!(rerank.endpoint_path, "custom/rerank");
    assert!(rerank.extra_params.is_empty());

    let embedding = config
        .resolve_llm_connection("emb-model", ServiceType::Embedding)
        .expect("embedding resolution must succeed");
    assert_eq!(
        embedding.endpoint_path, "embeddings",
        "unoverridden services keep their default path"
    );
}

#[test]
fn test_resolved_proxy_prefers_model_then_provider_setting() {
    let mut config = config_with_provider_and_models();

    let chat = config
        .llm
        .chat_models
        .get_mut("chat-model")
        .expect("chat model exists");
    chat.proxy_url = Some("http://127.0.0.1:8888".to_string());

    let connection = config
        .resolve_llm_connection("chat-model", ServiceType::Chat)
        .expect("chat resolution must succeed");
    assert_eq!(
        connection.proxy_url.as_deref(),
        Some("http://127.0.0.1:8888"),
        "a model proxy applies to that model only"
    );

    let embedding = config
        .resolve_llm_connection("emb-model", ServiceType::Embedding)
        .expect("embedding resolution must succeed");
    assert_eq!(
        embedding.proxy_url, None,
        "other models of the same provider stay direct"
    );

    {
        let provider = config
            .llm
            .providers
            .get_mut("mock-provider")
            .expect("provider exists");
        provider.proxy_url = Some("http://127.0.0.1:7890".to_string());
    }

    let embedding = config
        .resolve_llm_connection("emb-model", ServiceType::Embedding)
        .expect("embedding resolution must succeed");
    assert_eq!(
        embedding.proxy_url.as_deref(),
        Some("http://127.0.0.1:7890"),
        "the provider proxy covers its remaining models"
    );

    let chat = config
        .resolve_llm_connection("chat-model", ServiceType::Chat)
        .expect("chat resolution must succeed");
    assert_eq!(
        chat.proxy_url.as_deref(),
        Some("http://127.0.0.1:8888"),
        "the model proxy still outranks the provider proxy"
    );
}

#[test]
fn test_model_proxy_survives_the_config_file_pipeline() {
    let dir = tempfile::tempdir().expect("temp dir must be created");
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        r#"
[embedder]
default_model = "bge-m3"

[llm.providers.siliconflow]
name = "SiliconFlow"
base_url = "https://api.siliconflow.cn/v1"
api_keys = ["key"]

[llm.embedding_models.proxied-embed]
provider_id = "siliconflow"
model = "BAAI/bge-m3"
vector_dimension = 1024
proxy_url = "http://127.0.0.1:7890"

[llm.chat_models.sf-chat]
provider_id = "siliconflow"
model = "Qwen/Qwen3-32B"
"#,
    )
    .expect("config file must be written");

    let config = ConfigLoader::new()
        .with_path(&path)
        .load()
        .expect("config with per-model proxy must load");

    let proxied = config
        .resolve_embedding_config("proxied-embed")
        .expect("embedding resolution must succeed");
    assert_eq!(
        proxied.proxy_url.as_deref(),
        Some("http://127.0.0.1:7890"),
        "the model proxy reaches the embedding transport"
    );

    let direct = config
        .resolve_chat_config("sf-chat")
        .expect("chat resolution must succeed");
    assert_eq!(
        direct.proxy_url, None,
        "models without their own proxy stay direct"
    );
}

#[test]
fn test_resolve_llm_connection_missing_model() {
    let config = config_with_provider_and_models();
    assert!(
        config
            .resolve_llm_connection("nope", ServiceType::Chat)
            .is_err()
    );
    assert!(
        config
            .resolve_llm_connection("chat-model", ServiceType::Completion)
            .is_err(),
        "Completion has no registry"
    );
}

#[test]
fn test_resolve_chat_config_merges_model_and_provider() {
    let config = config_with_provider_and_models();
    let resolved = config
        .resolve_chat_config("chat-model")
        .expect("chat resolution must succeed");

    assert_eq!(resolved.model, "Qwen/Qwen3.5-4B");
    assert_eq!(resolved.temperature, 0.2);
    assert_eq!(resolved.max_tokens, 4096);
    assert_eq!(resolved.max_input_tokens, 8192);
    assert_eq!(resolved.endpoint_path, "custom/chat");
    assert_eq!(resolved.base_url, "https://api.mock.example.com/v1");
    assert_eq!(
        resolved.extra_params.get("extra"),
        Some(&serde_json::json!("value"))
    );
}

#[test]
fn test_resolve_embedding_config_includes_endpoint_path() {
    let config = config_with_provider_and_models();
    let resolved = config
        .resolve_embedding_config("emb-model")
        .expect("embedding resolution must succeed");
    assert_eq!(resolved.endpoint_path, "embeddings");
    assert_eq!(resolved.model, "bge-m3");
    assert_eq!(resolved.vector_dimension, 1024);
}

#[test]
fn test_vector_dimension_matches_default_embedding() {
    let mut config = config_with_provider_and_models();
    config.embedder.default_model = "emb-model".to_string();
    config.database.vector_local.vector_size = 1024;
    assert!(config.validate_structured().is_ok());
}

#[test]
fn test_vector_dimension_mismatch_fails_validation() {
    let mut config = config_with_provider_and_models();
    config.embedder.default_model = "emb-model".to_string();
    config.database.vector_local.vector_size = 768;
    let err = config
        .validate_structured()
        .expect_err("dimension mismatch must fail");
    assert!(err.to_string().contains("embedding dimension"));
}

#[test]
fn test_frontend_disabled_by_default() {
    let config = AppConfig::default();
    assert!(!config.server.frontend.enabled);
    assert_eq!(config.server.frontend.dir, "web");
    assert_eq!(config.server.frontend.index, "index.html");
    assert!(config.server.frontend.fallback);
    assert!(config.server.validate_structured().is_ok());
}

#[test]
fn test_frontend_toml_round_trip() {
    let raw = "[server.frontend]\nenabled = true\ndir = \"web\"\n";
    let config: AppConfig = toml::from_str(raw).expect("frontend section must parse");
    assert!(config.server.frontend.enabled);
    assert_eq!(config.server.host, "127.0.0.1");
    assert!(config.server.frontend.fallback);
}

#[test]
fn test_frontend_enabled_with_empty_dir_fails_validation() {
    let mut config = AppConfig::default();
    config.server.frontend.enabled = true;
    config.server.frontend.dir = "  ".to_string();
    let err = config
        .validate_structured()
        .expect_err("empty static dir must fail");
    assert!(err.to_string().contains("server.frontend.dir"));
}

#[test]
fn test_frontend_index_must_stay_inside_static_dir() {
    for bad in ["/etc/passwd", "../escape.html", "..", "sub/../escape.html"] {
        let mut config = AppConfig::default();
        config.server.frontend.enabled = true;
        config.server.frontend.index = bad.to_string();
        let err = config
            .validate_structured()
            .expect_err("escaping index must fail");
        assert!(
            err.to_string().contains("server.frontend.index"),
            "bad index '{bad}' must be rejected"
        );
    }
}

#[test]
fn test_frontend_resolve_validated_rejects_escaping_index() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("index.html"), "<html/>").expect("index fixture");
    let frontend = FrontendConfig {
        enabled: true,
        dir: dir.path().to_string_lossy().into_owned(),
        index: "../escape.html".to_string(),
        ..FrontendConfig::default()
    };
    assert!(frontend.resolve_validated().is_err());
}

#[test]
fn test_frontend_resolve_dir_prefers_absolute() {
    let frontend = FrontendConfig {
        dir: "/srv/cce/web".to_string(),
        ..FrontendConfig::default()
    };
    assert_eq!(
        frontend.resolve_dir(),
        std::path::PathBuf::from("/srv/cce/web")
    );
}

#[test]
fn test_frontend_resolve_validated_rejects_missing_dir() {
    let frontend = FrontendConfig {
        enabled: true,
        dir: "/definitely/missing/cce-web-dir".to_string(),
        ..FrontendConfig::default()
    };
    let err = frontend
        .resolve_validated()
        .expect_err("missing dir must fail");
    assert!(err.contains("/definitely/missing/cce-web-dir"));
}

#[test]
fn test_low_memory_preset_bounds_all_major_residents() {
    let mut config = AppConfig::default();
    config.database.sqlite.path = "/data/metadata.db".to_string();
    MemoryPreset::LowMemory.apply(&mut config);

    assert_eq!(config.memory_preset, Some(MemoryPreset::LowMemory));
    assert!(!config.orchestrator.batch.batch_stage_overlap);
    assert_eq!(
        config.orchestrator.batch.embedding_microbatch_concurrency,
        1
    );
    assert_eq!(config.relation.index.max_relations_per_file, 2000);
    assert_eq!(config.database.sqlite.cache_size, -8192);
    assert_eq!(config.database.sqlite.mmap_size, 0);
    assert_eq!(
        config.database.sqlite.temp_store,
        super::SqliteTempStore::File
    );
    assert_eq!(config.cache.engine.max_projects, 4);
    assert!(config.metrics.memory.eviction_enabled);
    assert_eq!(config.database.sqlite.path, "/data/metadata.db");
    // Local vector residency follows the preset: cold placement, host-derived
    // byte budgets (0 only where MemTotal is unavailable), quantization off
    // until its recall gate is recorded.
    assert_eq!(
        config.database.vector_local.memory_placement,
        crate::modules::MemoryPlacement::Cold
    );
    assert!(
        config.database.vector_local.memory_budget_bytes <= 1024 * 1024 * 1024,
        "budget must stay capped at 1 GiB"
    );
    assert_eq!(
        config.database.vector_local.memory_budget_bytes,
        config
            .database
            .vector_local
            .storage_build_memory_budget_bytes
    );
    assert_eq!(
        config.database.vector_local.quantization,
        crate::modules::QuantizationConfig::Disabled
    );
}

#[test]
fn test_sqlite_temp_store_env_parsing() {
    let toml = "temp_store = 'MEMORY'\nmax_project_clients = 3\n";
    let sqlite: super::SqliteConfig = toml::from_str(toml).expect("valid sqlite config");
    assert_eq!(sqlite.temp_store, super::SqliteTempStore::Memory);
    assert_eq!(sqlite.max_project_clients, 3);
    assert_eq!(super::SqliteTempStore::File.to_string(), "FILE");
}

#[test]
fn test_default_thresholds_derive_from_effective_memory_limit() {
    let config = AppConfig::default();
    let batch = &config.orchestrator.batch;
    match cce_utils::memory_limit_bytes() {
        Some(limit) => {
            assert_eq!(
                batch.arena_trim_rss_threshold_kb,
                (limit / 4).min(2 * 1024 * 1024 * 1024) / 1024
            );
            assert_eq!(
                batch.rss_ceiling_kb,
                (limit / 2).min(8 * 1024 * 1024 * 1024) / 1024
            );
        }
        None => {
            assert_eq!(batch.arena_trim_rss_threshold_kb, 0);
            assert_eq!(batch.rss_ceiling_kb, 0);
        }
    }
}

#[test]
fn test_memory_budget_summary_counts_component_quotas() {
    let mut config = AppConfig::default();
    config.cache.engine.max_projects = 2;
    config.cache.engine.max_total_bytes = 0;
    config.cache.chunk.max_bytes = 10 * 1024 * 1024;
    config.cache.query_result.max_bytes = 20 * 1024 * 1024;
    config.relation.shard.shard_lru_bytes = 30 * 1024 * 1024;
    config.database.sqlite.cache_size = -16 * 1024;
    config.database.sqlite.read_cache_size = -4 * 1024;
    config.database.sqlite.max_project_clients = 3;
    config.database.vector_local.memory_budget_bytes = 64 * 1024 * 1024;
    config.database.bm25.enabled = true;
    config.database.bm25.index_manager.writer_memory_budget = 5 * 1024 * 1024;

    let summary = config.memory_budget_summary();
    assert_eq!(summary.cache_bytes, 2 * 30 * 1024 * 1024);
    assert_eq!(summary.relation_shard_bytes, 2 * 2 * 30 * 1024 * 1024);
    assert_eq!(summary.sqlite_cache_bytes, 3 * 20 * 1024 * 1024);
    assert_eq!(summary.vector_budget_bytes, 64 * 1024 * 1024);
    assert_eq!(summary.bm25_writer_bytes, 5 * 1024 * 1024);
    assert!(summary.unbounded_components.is_empty());
    assert_eq!(
        summary.total_bytes(),
        summary.cache_bytes
            + summary.sqlite_cache_bytes
            + summary.vector_budget_bytes
            + summary.relation_shard_bytes
            + summary.bm25_writer_bytes
    );
}

#[test]
fn test_memory_budget_summary_applies_engine_total_budget() {
    let mut config = AppConfig::default();
    config.cache.engine.max_projects = 2;
    config.cache.engine.max_total_bytes = 60 * 1024 * 1024;
    config.cache.chunk.max_bytes = 20 * 1024 * 1024;
    config.cache.query_result.max_bytes = 40 * 1024 * 1024;
    config.relation.shard.shard_lru_bytes = 40 * 1024 * 1024;

    let summary = config.memory_budget_summary();
    // Weighted per-project sum (20 + 40 + 2 * 40 = 140 MiB) exceeds the
    // 30 MiB share; scaling brings every resident copy, including the two
    // relation snapshot copies, back to the configured total.
    assert!(
        summary.total_bytes().abs_diff(60 * 1024 * 1024) <= 64,
        "resident cache total {} must match the engine budget",
        summary.total_bytes()
    );
}

#[test]
fn test_memory_budget_summary_flags_unbounded_components() {
    let mut config = AppConfig::default();
    config.cache.engine.max_projects = 0;
    config.database.sqlite.max_project_clients = 0;
    config.database.vector_local.memory_budget_bytes = 0;

    let summary = config.memory_budget_summary();
    assert!(
        summary
            .unbounded_components
            .contains(&"cache.engine.max_projects")
    );
    assert!(
        summary
            .unbounded_components
            .contains(&"database.sqlite.max_project_clients")
    );
    assert!(
        summary
            .unbounded_components
            .contains(&"database.vector_local.memory_budget_bytes")
    );
}

#[test]
fn test_memory_budget_summary_exceeds_limit() {
    let within = MemoryBudgetSummary {
        limit_bytes: Some(100),
        cache_bytes: 55,
        sqlite_cache_bytes: 20,
        vector_budget_bytes: 10,
        relation_shard_bytes: 10,
        bm25_writer_bytes: 5,
        unbounded_components: Vec::new(),
    };
    assert_eq!(within.total_bytes(), 100);
    assert!(!within.exceeds_limit());

    let over = MemoryBudgetSummary {
        limit_bytes: Some(99),
        ..within.clone()
    };
    assert!(over.exceeds_limit());

    let unknown = MemoryBudgetSummary {
        limit_bytes: None,
        ..within
    };
    assert!(!unknown.exceeds_limit());
}

#[test]
fn test_resolve_memory_budgets_scales_relation_copies_and_derives_vector_budget() {
    let mut config = AppConfig::default();
    config.cache.engine.max_projects = 2;
    config.cache.engine.max_total_bytes = 60 * 1024 * 1024;
    config.cache.chunk.max_bytes = 20 * 1024 * 1024;
    config.cache.query_result.max_bytes = 40 * 1024 * 1024;
    config.relation.shard.shard_lru_bytes = 40 * 1024 * 1024;

    let limit = 8 * 1024 * 1024 * 1024;
    config.resolve_memory_budgets_with_limit(Some(limit));

    // Same weighted scale as the summary: 30 MiB share over 140 MiB.
    let scale = 30.0 / 140.0;
    assert_eq!(
        config.cache.chunk.max_bytes,
        (20.0 * 1024.0 * 1024.0 * scale) as usize
    );
    assert_eq!(
        config.cache.query_result.max_bytes,
        (40.0 * 1024.0 * 1024.0 * scale) as u64
    );
    assert_eq!(
        config.relation.shard.shard_lru_bytes,
        (40.0 * 1024.0 * 1024.0 * scale) as u64
    );
    // Local vector budgets derive from the limit when auto derivation is on.
    assert_eq!(
        config.database.vector_local.memory_budget_bytes,
        2 * 1024 * 1024 * 1024
    );
    assert_eq!(
        config
            .database
            .vector_local
            .storage_build_memory_budget_bytes,
        1024 * 1024 * 1024
    );
}

#[test]
fn test_resolve_memory_budgets_keeps_explicit_budgets_and_allows_unbounded() {
    let mut config = AppConfig::default();
    config.database.vector_local.memory_budget_bytes = 64 * 1024 * 1024;
    config.resolve_memory_budgets_with_limit(Some(8 * 1024 * 1024 * 1024));
    assert_eq!(
        config.database.vector_local.memory_budget_bytes,
        64 * 1024 * 1024
    );

    let mut unbounded = AppConfig::default();
    unbounded.database.vector_local.auto_memory_budget = false;
    unbounded.resolve_memory_budgets_with_limit(Some(8 * 1024 * 1024 * 1024));
    assert_eq!(unbounded.database.vector_local.memory_budget_bytes, 0);
    assert_eq!(
        unbounded
            .database
            .vector_local
            .storage_build_memory_budget_bytes,
        0
    );

    let mut missing_limit = AppConfig::default();
    missing_limit.resolve_memory_budgets_with_limit(None);
    assert_eq!(missing_limit.database.vector_local.memory_budget_bytes, 0);
}
