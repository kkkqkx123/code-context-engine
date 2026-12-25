//! HTTP router definition
//!
//! Defines all API routes and maps them to handler functions.

use axum::{
    Router,
    extract::DefaultBodyLimit,
    middleware,
    routing::{delete, get, post, put},
};

use super::handlers;
use super::log_paths;
use super::middleware::{MAX_REQUEST_BODY_BYTES, metrics_middleware, request_timeout_middleware};
use super::openapi::openapi_json;
use cce_api::paths as api_paths;
use cce_metrics::HttpMetrics;
use cce_server_shared::context::SharedContext;

/// Serve the OpenAPI document.
async fn serve_openapi() -> ([(&'static str, &'static str); 1], String) {
    ([("Content-Type", "application/json")], openapi_json())
}

/// Shared route table backing the local router and the admission router.
///
/// Neither state nor layers are applied here so both shapes serve the same
/// endpoints and differ only in middleware.
pub(crate) fn api_routes() -> Router<SharedContext> {
    let router = Router::new()
        // Index operations
        .route(
            api_paths::PROJECT_INDEX_INCREMENTAL_TEMPLATE,
            post(handlers::index::handle_incremental),
        )
        .route(api_paths::PARSE, post(handlers::index::handle_parse))
        // Summary generation (temporary, no storage)
        .route(api_paths::SUMMARY, post(handlers::summary::handle_summary))
        // Storage management
        .route(
            api_paths::PROJECT_INDEX_TEMPLATE,
            delete(handlers::storage::handle_clear_index),
        )
        .route(
            api_paths::PROJECT_INDEX_FILE_TEMPLATE,
            delete(handlers::storage::handle_delete_file),
        )
        .route(
            api_paths::PROJECT_INDEX_ENTITY_TEMPLATE,
            delete(handlers::storage::handle_delete_entity),
        )
        .route(
            api_paths::PROJECT_INDEX_BATCH_TEMPLATE,
            delete(handlers::storage::handle_batch_delete),
        )
        .route(
            api_paths::PROJECT_INDEX_STATS_TEMPLATE,
            get(handlers::storage::handle_index_stats),
        )
        .route(
            api_paths::STORAGE_STATUS,
            get(handlers::storage::handle_storage_status),
        )
        // Project management
        .route(
            api_paths::PROJECT,
            post(handlers::project::handle_create_project),
        )
        .route(
            api_paths::PROJECT,
            get(handlers::project::handle_list_projects),
        )
        .route(
            api_paths::PROJECT_DETAIL_TEMPLATE,
            get(handlers::project::handle_get_project),
        )
        .route(
            api_paths::PROJECT_DETAIL_TEMPLATE,
            put(handlers::project::handle_update_project),
        )
        .route(
            api_paths::PROJECT_DETAIL_TEMPLATE,
            delete(handlers::project::handle_delete_project),
        )
        .route(
            api_paths::PROJECT_INDEX_TEMPLATE,
            post(handlers::project::handle_project_index),
        )
        .route(
            api_paths::PROJECT_DEAD_LETTERS_TEMPLATE,
            get(handlers::project::handle_dead_letter_list),
        )
        .route(
            api_paths::PROJECT_DEAD_LETTERS_RETRY_TEMPLATE,
            post(handlers::project::handle_dead_letter_files_retry),
        )
        .route(
            api_paths::PROJECT_DEAD_LETTERS_ACK_TEMPLATE,
            post(handlers::project::handle_dead_letter_acknowledge),
        )
        .route(
            api_paths::PROJECT_RELOAD_TEMPLATE,
            post(handlers::project::handle_reload_project_config),
        )
        .route(
            api_paths::PROJECT_CONFIG_TEMPLATE,
            get(handlers::project::handle_get_project_config)
                .put(handlers::project::handle_update_project_config),
        )
        .route(
            api_paths::PROJECT_LLM_OVERVIEW_TEMPLATE,
            get(handlers::project::handle_get_project_llm_overview),
        )
        .route(
            api_paths::PROJECT_LLM_CONFIG_TEMPLATE,
            put(handlers::project::handle_update_project_llm_config),
        )
        .route(
            api_paths::PROJECT_LLM_TEST_TEMPLATE,
            post(handlers::project::handle_test_project_llm),
        )
        // Project-scoped entity queries
        .route(
            api_paths::FUNCTION_DETAIL_TEMPLATE,
            get(handlers::entity::handle_function_detail),
        )
        .route(
            api_paths::FUNCTION_CALLS_TEMPLATE,
            get(handlers::entity::handle_function_calls),
        )
        .route(
            api_paths::FUNCTION_CALLERS_TEMPLATE,
            get(handlers::entity::handle_function_callers),
        )
        .route(
            api_paths::CALL_CHAIN_TEMPLATE,
            get(handlers::entity::handle_call_chain),
        )
        .route(
            api_paths::CALL_PATH_TEMPLATE,
            get(handlers::entity::handle_call_path),
        )
        .route(
            api_paths::CLASS_INHERITANCE_TEMPLATE,
            get(handlers::entity::handle_class_inheritance),
        )
        .route(
            api_paths::CLASS_IMPLEMENTATIONS_TEMPLATE,
            get(handlers::entity::handle_class_implementations),
        )
        // Classification queries
        .route(
            api_paths::CLASSIFICATION_STATS_TEMPLATE,
            get(handlers::entity::get_classification_stats),
        )
        .route(
            api_paths::CLASSIFICATION_DETAIL_TEMPLATE,
            get(handlers::entity::get_relations_by_classification),
        )
        // Graph traversal (independent retrieval path)
        .route(
            api_paths::GRAPH_EGO_TEMPLATE,
            get(handlers::graph::handle_graph_ego),
        )
        .route(
            api_paths::GRAPH_PATH_TEMPLATE,
            get(handlers::graph::handle_graph_path),
        )
        .route(
            api_paths::GRAPH_SUBGRAPH_TEMPLATE,
            get(handlers::graph::handle_graph_subgraph),
        )
        .route(
            api_paths::GRAPH_COMPONENTS_TEMPLATE,
            get(handlers::graph::handle_graph_components),
        )
        .route(
            api_paths::GRAPH_COMMUNITIES_TEMPLATE,
            get(handlers::graph::handle_graph_communities),
        )
        .route(
            api_paths::GRAPH_EXPORT_TEMPLATE,
            get(handlers::graph::handle_graph_export),
        )
        .route(
            api_paths::GRAPH_IMPACT_TEMPLATE,
            get(handlers::graph::handle_graph_impact),
        )
        .route(
            api_paths::GRAPH_ENTITY_IMPACT_TEMPLATE,
            get(handlers::graph::handle_graph_entity_impact),
        )
        .route(
            api_paths::GRAPH_CYCLES_TEMPLATE,
            get(handlers::graph::handle_graph_cycles),
        )
        .route(
            api_paths::GRAPH_STRUCTURAL_TEMPLATE,
            get(handlers::graph::handle_graph_structural),
        )
        .route(
            api_paths::GRAPH_MODULE_TEMPLATE,
            get(handlers::graph::handle_graph_module),
        )
        .route(
            api_paths::GRAPH_TRACE_TEMPLATE,
            get(handlers::graph::handle_graph_trace),
        )
        .route(
            api_paths::GRAPH_CONTRACT_NODES_TEMPLATE,
            get(handlers::graph::handle_graph_contract_nodes),
        )
        .route(
            api_paths::GRAPH_CONTRACT_NODE_TEMPLATE,
            get(handlers::graph::handle_graph_contract_node),
        )
        .route(
            api_paths::GRAPH_CONTRACT_IMPACT_TEMPLATE,
            get(handlers::graph::handle_graph_contract_impact),
        )
        .route(
            api_paths::GRAPH_CONTRACT_UNRESOLVED_TEMPLATE,
            get(handlers::graph::handle_graph_contract_unresolved),
        )
        // Wiki context export
        .route(
            api_paths::WIKI_CONTEXT_TEMPLATE,
            get(handlers::wiki::handle_wiki_context),
        )
        .route(
            api_paths::WIKI_DIFF_TEMPLATE,
            post(handlers::wiki::handle_wiki_diff),
        )
        // Metrics
        .route(
            api_paths::METRICS,
            get(handlers::metrics::handle_get_metrics),
        )
        .route(
            api_paths::METRICS_JSON,
            get(handlers::metrics::handle_get_metrics_json),
        )
        .route(
            api_paths::METRICS_HISTORY,
            get(handlers::metrics::handle_get_metrics_history),
        )
        .route(
            api_paths::METRICS_CLEANUP,
            delete(handlers::metrics::handle_cleanup_metrics),
        )
        // Log management (part of the shared contract)
        .route(log_paths::LOGS, get(handlers::logs::handle_get_logs))
        .route(
            log_paths::LOGS_FILES,
            get(handlers::logs::handle_list_log_files),
        )
        .route(
            log_paths::LOGS_FILE_DOWNLOAD_TEMPLATE,
            get(handlers::logs::handle_download_log_file),
        )
        .route(
            log_paths::LOGS_FILE_TEMPLATE,
            delete(handlers::logs::handle_delete_log_file),
        )
        .route(
            log_paths::LOGS_ROTATE,
            post(handlers::logs::handle_rotate_logs),
        )
        .route(
            log_paths::LOGS_CONFIG,
            get(handlers::logs::handle_get_log_config)
                .put(handlers::logs::handle_update_log_config),
        )
        // Watch (hot reload) - project-scoped
        .route(
            api_paths::WATCH_START_TEMPLATE,
            post(handlers::watch::handle_start_watch),
        )
        .route(
            api_paths::WATCH_STOP_TEMPLATE,
            post(handlers::watch::handle_stop_watch),
        )
        .route(
            api_paths::WATCH_STATUS_TEMPLATE,
            get(handlers::watch::handle_watch_status),
        )
        // Configuration management
        .route(
            api_paths::CONFIG_RELOAD,
            post(handlers::config::handle_config_reload),
        )
        .route(
            api_paths::CONFIG_INFO,
            get(handlers::config::handle_config_info),
        )
        .route(
            api_paths::CONFIG_VALIDATE,
            get(handlers::config::handle_config_validate),
        )
        // Qdrant process lifecycle management
        .route(
            api_paths::QDRANT_PROCESS_STATUS,
            get(handlers::qdrant_admin::handle_qdrant_process_status),
        )
        .route(
            api_paths::QDRANT_PROCESS_START,
            post(handlers::qdrant_admin::handle_qdrant_process_start),
        )
        .route(
            api_paths::QDRANT_PROCESS_STOP,
            post(handlers::qdrant_admin::handle_qdrant_process_stop),
        )
        .route(
            api_paths::QDRANT_PROCESS_RESTART,
            post(handlers::qdrant_admin::handle_qdrant_process_restart),
        )
        // Search
        .route(api_paths::SEARCH, post(handlers::search::handle_search))
        // Aggregated search (multi-query with parallel retrieval)
        .route(
            api_paths::SEARCH_AGGREGATED,
            post(handlers::search::handle_aggregated_search),
        )
        // Entity search (FTS5)
        .route(
            api_paths::ENTITY_SEARCH,
            post(handlers::entity_search::handle_entity_search),
        )
        // Fuzzy file-path search
        .route(
            api_paths::SEARCH_FILES,
            post(handlers::search::handle_file_search),
        )
        // Bounded project file reads
        .route(
            api_paths::PROJECT_FILE_CONTENT_TEMPLATE,
            get(handlers::tools::handle_read_file),
        )
        .route(
            api_paths::PROJECT_FILE_OUTLINE_TEMPLATE,
            get(handlers::tools::handle_file_outline),
        )
        // Tools API
        .route(
            api_paths::TOOLS_COMPRESS,
            post(handlers::tools::handle_compress),
        )
        .route(
            api_paths::TOOLS_COMPRESS_BATCH,
            post(handlers::tools::handle_compress_batch),
        )
        .route(
            api_paths::TOOLS_DIAGNOSE,
            post(handlers::tools::handle_diagnose),
        )
        .route(api_paths::TOOLS_FOLD, post(handlers::tools::handle_fold))
        .route(
            api_paths::TOOLS_FOLD_BATCH,
            post(handlers::tools::handle_fold_batch),
        )
        .route(
            api_paths::SEARCH_KEYWORD,
            post(handlers::tools::handle_keyword_search),
        )
        .route(
            api_paths::TOOLS_SYMBOLS,
            post(handlers::tools::handle_get_symbols),
        )
        .route(
            api_paths::TOOLS_REFERENCES,
            post(handlers::tools::handle_find_references),
        )
        .route(
            api_paths::TOOLS_DEFINITION,
            post(handlers::tools::handle_goto_definition),
        )
        // Health monitoring
        .route(api_paths::HEALTH, get(handlers::health::handle_health))
        .route(
            api_paths::HEALTH_QDRANT,
            get(handlers::health::handle_qdrant_health),
        )
        .route(
            api_paths::HEALTH_EMBEDDING,
            get(handlers::health::handle_embedding_health),
        )
        .route(
            api_paths::HEALTH_BM25,
            get(handlers::health::handle_bm25_health),
        )
        // Retry queue management
        .route(
            api_paths::RETRY_QUEUE,
            get(handlers::retry_queue::handle_retry_queue_status),
        )
        .route(
            api_paths::RETRY_QUEUE_DEAD,
            get(handlers::retry_queue::handle_retry_queue_dead_list),
        )
        .route(
            api_paths::RETRY_QUEUE_DEAD,
            delete(handlers::retry_queue::handle_retry_queue_dead_clear),
        )
        .route(
            api_paths::RETRY_QUEUE_PROCESS,
            post(handlers::retry_queue::handle_retry_queue_process),
        )
        .route(
            api_paths::RETRY_QUEUE,
            delete(handlers::retry_queue::handle_retry_queue_clear),
        );

    // Self-hosted OpenAPI document and WebSocket log stream are excluded from
    // the HTTP payload contract tests and from the bounded request body/timeout
    // layers (the WebSocket connection is intentionally long-lived).
    router
        .route("/api-docs/openapi.json", get(serve_openapi))
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BODY_BYTES))
        .layer(middleware::from_fn(request_timeout_middleware))
        .route(log_paths::LOGS_WS, get(handlers::logs::handle_ws_logs))
}

/// Create API router with all routes
///
/// When `[server.frontend]` is enabled, the static file router merges in
/// beside the API routes. API routes always win on path conflicts, and a
/// misconfigured static directory fails router construction so the server
/// refuses to start instead of serving a half-broken page. The metrics
/// layer stays outermost so it also observes static traffic; static paths
/// normalize to the dedicated static bucket instead of per-file labels.
pub fn create_router(state: SharedContext) -> anyhow::Result<Router> {
    let server = cce_config::Settings::server()
        .map_err(|e| anyhow::anyhow!("Failed to load server config: {e}"))?;
    create_router_with_frontend(state, &server.frontend)
}

/// Create API router with an explicit frontend config.
///
/// The Settings-backed entry point above delegates here; integration tests
/// use this form directly so no global configuration is touched.
pub fn create_router_with_frontend(
    state: SharedContext,
    frontend: &cce_config::FrontendConfig,
) -> anyhow::Result<Router> {
    // Create HTTP metrics wrapper for middleware. The metrics layer stays
    // outermost so it also observes static traffic on the merged router;
    // static paths land in the dedicated static bucket.
    let http_metrics = HttpMetrics::new(state.engine.metrics_registry());

    let mut router = api_routes();
    if let Some(static_router) = super::static_files::static_router_from_config(frontend)? {
        router = router.merge(static_router);
    }

    Ok(router
        // Inject state
        .with_state(state)
        // Apply metrics middleware to all routes
        .layer(middleware::from_fn(metrics_middleware(http_metrics))))
}
