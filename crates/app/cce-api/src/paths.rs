//! Single source of truth for shared HTTP route paths.
//!
//! Server routers register these templates and `cce-client` expands them into
//! concrete paths. Templates use the unified project placeholder so routers,
//! clients and documentation never diverge.
//!
//! The console log endpoints are part of the contract: their payloads are
//! modeled in `cce_api::models::logs`, so the web console and the desktop
//! client read one shape. Only the WebSocket stream stays outside it, because
//! its frames are not HTTP payloads.

/// Project identifier placeholder used by every project scoped template.
pub const PROJECT_ID_PLACEHOLDER: &str = "{project_id}";

/// Identifier placeholder used by id scoped templates (entity, file, name).
pub const ID_PLACEHOLDER: &str = "{id}";

/// File path placeholder used by storage templates.
pub const FILE_PATH_PLACEHOLDER: &str = "{path}";

pub const PARSE: &str = "/api/tools/parse";
pub const SUMMARY: &str = "/api/tools/summary";
pub const PROJECT_INDEX_INCREMENTAL_TEMPLATE: &str = "/api/project/{project_id}/index/incremental";
pub const PROJECT_INDEX_FILE_TEMPLATE: &str = "/api/project/{project_id}/index/file/{path}";
pub const PROJECT_INDEX_ENTITY_TEMPLATE: &str = "/api/project/{project_id}/index/entity/{id}";
pub const PROJECT_INDEX_BATCH_TEMPLATE: &str = "/api/project/{project_id}/index/batch";
pub const PROJECT_INDEX_STATS_TEMPLATE: &str = "/api/project/{project_id}/index/stats";
pub const PROJECT_FILE_CONTENT_TEMPLATE: &str = "/api/project/{project_id}/file/content";
pub const PROJECT_FILE_OUTLINE_TEMPLATE: &str = "/api/project/{project_id}/file/outline";
pub const STORAGE_STATUS: &str = "/api/storage/status";

pub const LOGS: &str = "/api/logs";
pub const LOGS_FILES: &str = "/api/logs/files";
pub const LOGS_FILE_TEMPLATE: &str = "/api/logs/files/{name}";
pub const LOGS_FILE_DOWNLOAD_TEMPLATE: &str = "/api/logs/files/{name}/download";
pub const LOGS_ROTATE: &str = "/api/logs/rotate";
pub const LOGS_CONFIG: &str = "/api/logs/config";
/// WebSocket log stream; not an HTTP payload, so not in the OpenAPI document.
pub const LOGS_WS: &str = "/ws/logs";

pub const PROJECT: &str = "/api/project";
pub const PROJECT_DETAIL_TEMPLATE: &str = "/api/project/{project_id}";
pub const PROJECT_INDEX_TEMPLATE: &str = "/api/project/{project_id}/index";
pub const PROJECT_DEAD_LETTERS_TEMPLATE: &str = "/api/project/{project_id}/dead-letters";
pub const PROJECT_DEAD_LETTERS_RETRY_TEMPLATE: &str =
    "/api/project/{project_id}/dead-letters/retry";
pub const PROJECT_DEAD_LETTERS_ACK_TEMPLATE: &str =
    "/api/project/{project_id}/dead-letters/acknowledge";
pub const PROJECT_RELOAD_TEMPLATE: &str = "/api/project/{project_id}/reload";
pub const PROJECT_CONFIG_TEMPLATE: &str = "/api/project/{project_id}/config";
pub const PROJECT_LLM_OVERVIEW_TEMPLATE: &str = "/api/project/{project_id}/llm/overview";
pub const PROJECT_LLM_CONFIG_TEMPLATE: &str = "/api/project/{project_id}/llm/config";
pub const PROJECT_LLM_TEST_TEMPLATE: &str = "/api/project/{project_id}/llm/test";

pub const FUNCTION_DETAIL_TEMPLATE: &str = "/api/project/{project_id}/function/{id}";
pub const FUNCTION_CALLS_TEMPLATE: &str = "/api/project/{project_id}/function/{id}/calls";
pub const FUNCTION_CALLERS_TEMPLATE: &str = "/api/project/{project_id}/function/{id}/callers";
pub const CALL_CHAIN_TEMPLATE: &str = "/api/project/{project_id}/call-chain/{id}";
pub const CALL_PATH_TEMPLATE: &str = "/api/project/{project_id}/call-path";
pub const CLASS_INHERITANCE_TEMPLATE: &str = "/api/project/{project_id}/class/{id}/inheritance";
pub const CLASS_IMPLEMENTATIONS_TEMPLATE: &str =
    "/api/project/{project_id}/class/{id}/implementations";
pub const CLASSIFICATION_STATS_TEMPLATE: &str =
    "/api/project/{project_id}/relations/classification/stats";
pub const CLASSIFICATION_DETAIL_TEMPLATE: &str =
    "/api/project/{project_id}/relations/classification/{classification}";

pub const GRAPH_EGO_TEMPLATE: &str = "/api/project/{project_id}/graph/ego";
pub const GRAPH_PATH_TEMPLATE: &str = "/api/project/{project_id}/graph/path";
pub const GRAPH_SUBGRAPH_TEMPLATE: &str = "/api/project/{project_id}/graph/subgraph";
pub const GRAPH_COMPONENTS_TEMPLATE: &str = "/api/project/{project_id}/graph/components";
pub const GRAPH_COMMUNITIES_TEMPLATE: &str = "/api/project/{project_id}/graph/communities";
pub const GRAPH_EXPORT_TEMPLATE: &str = "/api/project/{project_id}/graph/export";
pub const GRAPH_IMPACT_TEMPLATE: &str = "/api/project/{project_id}/graph/impact";
pub const GRAPH_ENTITY_IMPACT_TEMPLATE: &str = "/api/project/{project_id}/graph/entity-impact";
pub const GRAPH_CYCLES_TEMPLATE: &str = "/api/project/{project_id}/graph/cycles";
pub const GRAPH_STRUCTURAL_TEMPLATE: &str = "/api/project/{project_id}/graph/structural";
pub const GRAPH_MODULE_TEMPLATE: &str = "/api/project/{project_id}/graph/module";
pub const GRAPH_TRACE_TEMPLATE: &str = "/api/project/{project_id}/graph/trace";
pub const GRAPH_CONTRACT_NODES_TEMPLATE: &str = "/api/project/{project_id}/graph/contract/nodes";
pub const GRAPH_CONTRACT_NODE_TEMPLATE: &str = "/api/project/{project_id}/graph/contract/node";
pub const GRAPH_CONTRACT_IMPACT_TEMPLATE: &str = "/api/project/{project_id}/graph/contract/impact";
pub const GRAPH_CONTRACT_UNRESOLVED_TEMPLATE: &str =
    "/api/project/{project_id}/graph/contract/unresolved";

pub const METRICS: &str = "/api/metrics";
pub const METRICS_JSON: &str = "/api/metrics/json";
pub const METRICS_HISTORY: &str = "/api/metrics/history";
pub const METRICS_CLEANUP: &str = "/api/metrics/cleanup";

pub const WATCH_START_TEMPLATE: &str = "/api/project/{project_id}/watch/start";
pub const WATCH_STOP_TEMPLATE: &str = "/api/project/{project_id}/watch/stop";
pub const WATCH_STATUS_TEMPLATE: &str = "/api/project/{project_id}/watch/status";

pub const CONFIG_RELOAD: &str = "/api/config/reload";
pub const CONFIG_INFO: &str = "/api/config";
pub const CONFIG_VALIDATE: &str = "/api/config/validate";

pub const QDRANT_PROCESS_STATUS: &str = "/api/qdrant/process/status";
pub const QDRANT_PROCESS_START: &str = "/api/qdrant/process/start";
pub const QDRANT_PROCESS_STOP: &str = "/api/qdrant/process/stop";
pub const QDRANT_PROCESS_RESTART: &str = "/api/qdrant/process/restart";

pub const SEARCH: &str = "/api/search";
pub const SEARCH_AGGREGATED: &str = "/api/search/aggregated";
pub const SEARCH_KEYWORD: &str = "/api/search/keyword";
pub const SEARCH_FILES: &str = "/api/search/files";
pub const ENTITY_SEARCH: &str = "/api/search/entities";

pub const WIKI_CONTEXT_TEMPLATE: &str = "/api/project/{project_id}/wiki/context";
pub const WIKI_DIFF_TEMPLATE: &str = "/api/project/{project_id}/wiki/diff";

pub const TOOLS_COMPRESS: &str = "/api/tools/compress";
pub const TOOLS_COMPRESS_BATCH: &str = "/api/tools/compress/batch";
pub const TOOLS_DIAGNOSE: &str = "/api/tools/diagnose";
pub const TOOLS_FOLD: &str = "/api/tools/fold";

pub const TOOLS_FOLD_BATCH: &str = "/api/tools/fold/batch";
pub const TOOLS_SYMBOLS: &str = "/api/tools/symbols";
pub const TOOLS_REFERENCES: &str = "/api/tools/references";
pub const TOOLS_DEFINITION: &str = "/api/tools/definition";

pub const HEALTH: &str = "/api/health";
pub const HEALTH_QDRANT: &str = "/api/health/qdrant";
pub const HEALTH_EMBEDDING: &str = "/api/health/embedding";
pub const HEALTH_BM25: &str = "/api/health/bm25";

pub const RETRY_QUEUE: &str = "/api/retry-queue";
pub const RETRY_QUEUE_DEAD: &str = "/api/retry-queue/dead";
pub const RETRY_QUEUE_PROCESS: &str = "/api/retry-queue/process";

pub const INGEST_MANIFEST_TEMPLATE: &str = "/api/project/{project_id}/ingest/manifest";
pub const INGEST_BATCH_TEMPLATE: &str = "/api/project/{project_id}/ingest/batch";
pub const INGEST_COMMIT_TEMPLATE: &str = "/api/project/{project_id}/ingest/commit";
pub const INGEST_EVENT_TEMPLATE: &str = "/api/project/{project_id}/ingest/event";

pub const ADMISSION_STATS: &str = "/api/admission/stats";

/// Build a project scoped path from a template holding the unified placeholder.
pub fn project_scoped(template: &str, project_id: i64) -> String {
    template.replace(PROJECT_ID_PLACEHOLDER, &project_id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn templates_use_unified_project_placeholder() {
        let templates = [
            PROJECT_DETAIL_TEMPLATE,
            PROJECT_INDEX_TEMPLATE,
            PROJECT_DEAD_LETTERS_TEMPLATE,
            PROJECT_DEAD_LETTERS_RETRY_TEMPLATE,
            PROJECT_DEAD_LETTERS_ACK_TEMPLATE,
            PROJECT_RELOAD_TEMPLATE,
            PROJECT_CONFIG_TEMPLATE,
            PROJECT_LLM_OVERVIEW_TEMPLATE,
            PROJECT_LLM_CONFIG_TEMPLATE,
            PROJECT_LLM_TEST_TEMPLATE,
            FUNCTION_DETAIL_TEMPLATE,
            GRAPH_EGO_TEMPLATE,
            WATCH_START_TEMPLATE,
            INGEST_MANIFEST_TEMPLATE,
        ];
        for template in templates {
            assert!(
                template.contains(PROJECT_ID_PLACEHOLDER),
                "template missing unified placeholder: {template}"
            );
            assert!(
                !template.contains("{id}/ingest") && !template.contains("/project/{id}"),
                "legacy placeholder leaked: {template}"
            );
        }
    }

    #[test]
    fn static_paths_have_no_placeholders() {
        let statics = [
            SEARCH,
            SEARCH_AGGREGATED,
            SEARCH_KEYWORD,
            SEARCH_FILES,
            ENTITY_SEARCH,
            TOOLS_FOLD,
            TOOLS_FOLD_BATCH,
            HEALTH,
            RETRY_QUEUE,
            ADMISSION_STATS,
        ];
        for path in statics {
            assert!(!path.contains('{'), "static path must not template: {path}");
        }
    }

    #[test]
    fn project_scoped_expands_the_placeholder() {
        assert_eq!(project_scoped(PROJECT_DETAIL_TEMPLATE, 7), "/api/project/7");
        assert_eq!(
            project_scoped(INGEST_MANIFEST_TEMPLATE, 7),
            "/api/project/7/ingest/manifest"
        );
        assert_eq!(
            project_scoped(WATCH_STATUS_TEMPLATE, 7),
            "/api/project/7/watch/status"
        );
    }

    #[test]
    fn all_static_paths_are_unique() {
        let all = [
            PARSE,
            SUMMARY,
            STORAGE_STATUS,
            LOGS,
            LOGS_FILES,
            LOGS_FILE_TEMPLATE,
            LOGS_FILE_DOWNLOAD_TEMPLATE,
            LOGS_ROTATE,
            LOGS_CONFIG,
            LOGS_WS,
            PROJECT,
            METRICS,
            METRICS_JSON,
            METRICS_HISTORY,
            METRICS_CLEANUP,
            CONFIG_RELOAD,
            CONFIG_INFO,
            CONFIG_VALIDATE,
            QDRANT_PROCESS_STATUS,
            QDRANT_PROCESS_START,
            QDRANT_PROCESS_STOP,
            QDRANT_PROCESS_RESTART,
            SEARCH,
            SEARCH_AGGREGATED,
            SEARCH_KEYWORD,
            SEARCH_FILES,
            ENTITY_SEARCH,
            TOOLS_COMPRESS,
            TOOLS_COMPRESS_BATCH,
            TOOLS_DIAGNOSE,
            TOOLS_FOLD,
            TOOLS_FOLD_BATCH,
            TOOLS_SYMBOLS,
            TOOLS_REFERENCES,
            TOOLS_DEFINITION,
            HEALTH,
            HEALTH_QDRANT,
            HEALTH_EMBEDDING,
            HEALTH_BM25,
            RETRY_QUEUE,
            RETRY_QUEUE_DEAD,
            RETRY_QUEUE_PROCESS,
            ADMISSION_STATS,
        ];
        let mut seen = HashSet::new();
        for path in all {
            assert!(seen.insert(path), "duplicate static path: {path}");
        }
    }
}
