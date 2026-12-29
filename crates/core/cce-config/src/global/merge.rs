use crate::merge::Mergeable;
use crate::project::ProjectAppConfig;

use super::AppConfig;

impl AppConfig {
    /// Merge with project-level configuration
    ///
    /// This method creates a new configuration by merging the global config
    /// with project-specific overrides. Only the fields present in the project
    /// config are overridden; all other fields retain their global values.
    ///
    /// # Design Principles
    ///
    /// - Project config can override: scanner, grouper, orchestrator, relation, ast_to_nl, license_header, summary, embedder (model only), llm (chat/rerank models), plugins
    /// - Project config CANNOT override: server, database, logger, export
    /// - Storage location (data_dir, index_path, collection) stays global for the shared engine;
    ///   per-project storage tuning applies globally and is not isolated
    /// - Embedder override is limited to model selection; API keys and base_url remain from global
    /// - LLM override allows projects to specify different chat/rerank models while keeping provider credentials global
    /// - Sensitive settings (API keys, URLs) remain in global config
    pub fn merge_with_project(&self, project: &ProjectAppConfig) -> AppConfig {
        let mut merged = self.clone();

        // --- Embedder: single-field override ---
        if let Some(ref project_embedder) = project.embedder
            && let Some(ref model) = project_embedder.model
        {
            merged.embedder.default_model = model.clone();
        }

        // --- LLM: field-by-field override ---
        if let Some(ref project_llm) = project.llm {
            merged.llm.defaults.chat.merge(&project_llm.chat_model);
            merged.llm.defaults.rerank.merge(&project_llm.rerank_model);
            if let Some(enable) = project_llm.enable_rerank {
                merged.rerank.enabled = enable;
            }
            if let Some(max) = project_llm.rerank_max_candidates {
                merged.rerank.max_candidates = max;
            }
        }

        // --- Field patches: absent fields inherit the global value, only
        // --- explicitly given fields override it.
        if let Some(ref scanner) = project.scanner {
            merged.scanner.merge(scanner);
        }
        if let Some(ref plugins) = project.plugins {
            merged.plugins = plugins.clone();
        }
        if let Some(ref grouper) = project.grouper {
            merged.grouper.merge(grouper);
        }
        if let Some(ref relation) = project.relation {
            merged.relation.merge(relation);
        }
        if let Some(ref symbol_resolution) = project.symbol_resolution {
            merged.symbol_resolution.merge(symbol_resolution);
        }
        if let Some(ref ast_to_nl) = project.ast_to_nl {
            merged.ast_to_nl.merge(ast_to_nl);
        }
        if let Some(ref license_header) = project.license_header {
            merged.license_header.merge(license_header);
        }
        if let Some(ref summary) = project.summary {
            merged.summary.merge(summary);
        }

        // --- Orchestrator: patch merge via Mergeable trait ---
        if let Some(ref project_orchestrator) = project.orchestrator {
            merged.orchestrator.merge(project_orchestrator);
        }

        // --- Storage: complex merge (unchanged, too specialized for generic trait) ---
        merge_storage(&mut merged, project);

        merged
    }
}

/// Storage merge helper — kept separate because Qdrant uses patch/apply patterns.
fn merge_storage(merged: &mut AppConfig, project: &ProjectAppConfig) {
    if let Some(ref project_storage) = project.storage {
        // Local vector tuning
        if let Some(ref project_local) = project_storage.vector_local {
            if let Some(m) = project_local.hnsw_m {
                merged.database.vector_local.hnsw_m = Some(m);
            }
            if let Some(ef) = project_local.hnsw_ef_construct {
                merged.database.vector_local.hnsw_ef_construct = Some(ef);
            }
            if let Some(ef) = project_local.hnsw_ef_search {
                merged.database.vector_local.hnsw_ef_search = Some(ef);
            }
            if let Some(threshold) = project_local.full_scan_threshold {
                merged.database.vector_local.full_scan_threshold = Some(threshold);
            }
            if let Some(threads) = project_local.hnsw_max_indexing_threads {
                merged.database.vector_local.hnsw_max_indexing_threads = Some(threads);
            }
            if let Some(placement) = project_local.memory_placement {
                merged.database.vector_local.memory_placement = placement;
            }
            if let Some(budget) = project_local.memory_budget_bytes {
                merged.database.vector_local.memory_budget_bytes = budget;
            }
            if let Some(auto) = project_local.auto_memory_budget {
                merged.database.vector_local.auto_memory_budget = auto;
            }
            if let Some(budget) = project_local.storage_build_memory_budget_bytes {
                merged
                    .database
                    .vector_local
                    .storage_build_memory_budget_bytes = budget;
            }
            if let Some(ref quantization) = project_local.quantization {
                merged.database.vector_local.quantization = quantization.clone();
            }
            if let Some(oversampling) = project_local.quantization_oversampling {
                merged.database.vector_local.quantization_oversampling = Some(oversampling);
            }
        }
        // Qdrant
        if let Some(ref project_qdrant) = project_storage.qdrant {
            if let Some(preset) = project_qdrant.preset {
                merged.database.qdrant.preset = preset;
            }
            if let Some(ref hnsw_patch) = project_qdrant.hnsw {
                let base = merged
                    .database
                    .qdrant
                    .hnsw
                    .clone()
                    .or_else(|| merged.database.qdrant.preset.hnsw_config())
                    .unwrap_or_default();
                merged.database.qdrant.hnsw = Some(base.apply(hnsw_patch));
            }
            if let Some(ref vs_patch) = project_qdrant.vector_storage {
                let base = merged
                    .database
                    .qdrant
                    .vector_storage
                    .clone()
                    .unwrap_or_default();
                merged.database.qdrant.vector_storage = Some(base.apply(vs_patch));
            }
            if let Some(ref quant) = project_qdrant.quantization {
                merged.database.qdrant.quantization = Some(quant.clone());
            }
            if let Some(ref wal_patch) = project_qdrant.wal {
                let base = merged
                    .database
                    .qdrant
                    .wal
                    .clone()
                    .unwrap_or_else(|| merged.database.qdrant.preset.wal_config());
                merged.database.qdrant.wal = Some(base.apply(wal_patch));
            }
        }
        // BM25
        if let Some(ref project_bm25) = project_storage.bm25 {
            if let Some(enabled) = project_bm25.enabled {
                merged.database.bm25.enabled = enabled;
            }
            if let Some(ref algorithm) = project_bm25.algorithm {
                merged.database.bm25.algorithm = algorithm.clone();
            }
        }
        // IndexManager
        if let Some(ref index_manager) = project_storage.index_manager {
            merged.database.bm25.index_manager.writer_memory_budget =
                index_manager.writer_memory_budget;
            if let Some(threads) = index_manager.writer_num_threads {
                merged.database.bm25.index_manager.writer_num_threads = Some(threads);
            }
            merged.database.bm25.index_manager.reload_policy = index_manager.reload_policy.clone();
        }
    }
}
