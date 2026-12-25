//! Project management and indexing tools for the MCP surface.
//!
//! Listing, metadata lookup, full indexing, and incremental re-indexing
//! delegate to the shared engine's metadata store, project registry, and hot
//! update coordinator.

use cce_orchestrator::IndexOptions;
use cce_server_shared::context::SharedContext;
use cce_types::error_codes;
use rmcp::model::CallToolResult;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;

use super::support::{is_valid_deleted_shape, tool_failure, tool_success};

/// Arguments for full indexing.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct IndexProjectArgs {
    /// Project ID to index (required).
    pub project_id: i64,
    /// Optional root directory override. When omitted the project's registered
    /// root path is used.
    #[serde(default)]
    pub root_dir: Option<String>,
    /// File extensions to include (e.g. ["rs", "py"]). Empty uses project config.
    #[serde(default)]
    pub extensions: Option<Vec<String>>,
    /// Directories to exclude. Empty uses project config.
    #[serde(default)]
    pub exclude_dirs: Option<Vec<String>>,
}

/// Arguments for incremental indexing of explicit file changes.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct IncrementalIndexArgs {
    /// Project ID to update (required).
    pub project_id: i64,
    /// Changed files, each path relative to the project root.
    #[schemars(length(min = 1))]
    pub files: Vec<String>,
    /// Whether each file was deleted. Empty (all false), a single boolean
    /// applied to all files, or one boolean per file.
    #[serde(default)]
    pub deleted: Option<Vec<bool>>,
}

/// Arguments that only need a project ID.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ProjectArgs {
    /// Project ID (required).
    #[schemars(range(min = 1))]
    pub project_id: i64,
}

/// Run the list projects tool call.
pub async fn list_projects(state: &Arc<SharedContext>) -> Result<CallToolResult, rmcp::ErrorData> {
    match cce_server_shared::services::project::list_projects(state).await {
        Ok(projects) => {
            let total = projects.len();
            Ok(tool_success(cce_api::models::ProjectListResponse {
                projects,
                total,
            }))
        }
        Err(error) => Ok(tool_failure(error.error_code(), error.to_string())),
    }
}

/// Run the get project tool call.
pub async fn get_project(
    state: &Arc<SharedContext>,
    args: ProjectArgs,
) -> Result<CallToolResult, rmcp::ErrorData> {
    match state
        .engine
        .project_registry()
        .get_or_load(args.project_id)
        .await
    {
        Ok(entry) => Ok(tool_success(cce_api::models::ProjectDetailResponse {
            project: cce_api::models::ProjectConfig {
                project_id: entry.metadata.id,
                name: entry.metadata.name,
                root_path: entry.metadata.root_path,
                extensions: entry.metadata.extensions,
                exclude_dirs: entry.metadata.exclude_dirs,
                respect_gitignore: entry.metadata.respect_gitignore,
                ignore_patterns: entry.metadata.ignore_patterns,
                created_at: entry.metadata.created_at,
                last_indexed: entry.metadata.last_indexed,
            },
        })),
        Err(error) => Ok(tool_failure(
            error_codes::ENTITY_NOT_FOUND,
            format!("get_project failed: {error}"),
        )),
    }
}

/// Run the full index tool call.
pub async fn index_project(
    state: &Arc<SharedContext>,
    args: IndexProjectArgs,
) -> Result<CallToolResult, rmcp::ErrorData> {
    // Only explicit request overrides are passed through; empty lists mean
    // "use the effective project configuration", which the engine resolves
    // from the merged registry configuration.
    let mut options = match args.root_dir.clone() {
        Some(dir) => IndexOptions::new(PathBuf::from(dir)),
        None => IndexOptions::default(),
    }
    .with_extensions(Vec::new())
    .with_exclude_dirs(Vec::new());
    if let Some(extensions) = args.extensions.clone()
        && !extensions.is_empty()
    {
        options = options.with_extensions(extensions);
    }
    if let Some(exclude_dirs) = args.exclude_dirs.clone()
        && !exclude_dirs.is_empty()
    {
        options = options.with_exclude_dirs(exclude_dirs);
    }
    match state.engine.index(args.project_id, options).await {
        Ok(result) => {
            // A partial index still produces a usable result: it stays on
            // the success channel with per-file errors in-band, mirroring
            // the HTTP project-index response. Only a real execution
            // failure goes through the error envelope.
            Ok(tool_success(
                cce_server_shared::services::index::index_response_from_result(
                    result,
                    args.project_id,
                ),
            ))
        }
        Err(error) => Ok(tool_failure(
            error_codes::INTERNAL_ERROR,
            format!("index_project failed: {error}"),
        )),
    }
}

/// Typed payload of the incremental index tool.
#[derive(Debug, Serialize)]
pub struct IncrementalIndexPayload {
    pub project_id: i64,
    pub operation_id: String,
    pub status: String,
}

/// Run the incremental index tool call.
pub async fn incremental_index(
    state: &Arc<SharedContext>,
    args: IncrementalIndexArgs,
) -> Result<CallToolResult, rmcp::ErrorData> {
    let deleted = args.deleted.clone().unwrap_or_default();
    if !is_valid_deleted_shape(deleted.len(), args.files.len()) {
        return Ok(tool_failure(
            error_codes::INVALID_INPUT,
            "`deleted` must be empty, length 1, or match the number of files".to_string(),
        ));
    }
    let mut changes: Vec<(PathBuf, bool)> = Vec::with_capacity(args.files.len());
    for (index, file) in args.files.iter().enumerate() {
        let is_deleted = match deleted.len() {
            0 => false,
            1 => deleted[0],
            _ => deleted[index],
        };
        changes.push((PathBuf::from(file), is_deleted));
    }
    let coordinator = match state
        .engine
        .get_hot_update_coordinator(args.project_id)
        .await
    {
        Ok(coordinator) => coordinator,
        Err(error) => {
            return Ok(tool_failure(
                error_codes::SERVICE_UNAVAILABLE,
                format!("hot update coordinator unavailable: {error}"),
            ));
        }
    };
    let coordinator = coordinator.lock().await;
    match coordinator.run_explicit_changes(changes).await {
        Ok(result) => Ok(tool_success(IncrementalIndexPayload {
            project_id: args.project_id,
            operation_id: result.operation_id,
            status: format!("{:?}", result.status),
        })),
        Err(error) => Ok(tool_failure(
            error_codes::INTERNAL_ERROR,
            format!("incremental_index failed: {error}"),
        )),
    }
}

/// Relation fields exposed by the health tool.
///
/// The shape is diagnostic-only: existing keys keep their meaning and the
/// rebuild marker lets a client distinguish "serving a stale generation while
/// a full rebuild runs" from "index needs a rebuild".
#[derive(Debug, Serialize)]
pub struct RelationHealthPayload {
    pub active_epoch: i64,
    pub runtime_epoch: i64,
    pub rebuild_required: bool,
    pub relation_rebuilding: bool,
}

impl From<&cce_server_shared::runtime::RelationCapabilityInfo> for RelationHealthPayload {
    fn from(info: &cce_server_shared::runtime::RelationCapabilityInfo) -> Self {
        Self {
            active_epoch: info.active_epoch,
            runtime_epoch: info.runtime_epoch,
            rebuild_required: info.rebuild_required,
            relation_rebuilding: info.relation_rebuilding,
        }
    }
}

/// Typed payload of the project health tool.
#[derive(Debug, Serialize)]
pub struct HealthPayload {
    pub project_id: i64,
    pub metadata_store_configured: bool,
    pub bm25_enabled: bool,
    pub relation: Option<RelationHealthPayload>,
}

/// Run the engine health tool call.
pub async fn health(
    state: &Arc<SharedContext>,
    args: ProjectArgs,
) -> Result<CallToolResult, rmcp::ErrorData> {
    let relation = state
        .engine
        .get_relation_capability_info(args.project_id)
        .await
        .ok()
        .as_ref()
        .map(RelationHealthPayload::from);
    let bm25_enabled = { state.engine.fulltext().diagnose_summary().await.reachable };
    Ok(tool_success(HealthPayload {
        project_id: args.project_id,
        metadata_store_configured: state.engine.metadata_store().is_some(),
        bm25_enabled,
        relation,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incremental_index_deleted_defaults_to_none() {
        let args: IncrementalIndexArgs =
            serde_json::from_value(serde_json::json!({"project_id": 3, "files": ["src/a.rs"]}))
                .expect("minimal incremental args deserialize");
        assert!(args.deleted.is_none());
    }

    #[test]
    fn deleted_shape_accepts_empty_single_and_aligned() {
        assert!(is_valid_deleted_shape(0, 3));
        assert!(is_valid_deleted_shape(1, 3));
        assert!(is_valid_deleted_shape(3, 3));
        assert!(!is_valid_deleted_shape(2, 3));
    }

    #[test]
    fn relation_health_payload_reports_the_rebuild_marker() {
        let mut info = cce_server_shared::runtime::RelationCapabilityInfo {
            enabled: true,
            available: true,
            state: cce_server_shared::runtime::RelationRuntimeState::Updating,
            relation_epoch: 7,
            relation_rebuilding: true,
            entity_count: 10,
            relation_count: 20,
            integrity: None,
            last_error: None,
            failure_count: 0,
            stale: true,
            stale_reason: None,
            last_successful_epoch: 7,
            pending_operation_id: None,
            active_epoch: 7,
            runtime_epoch: 7,
            snapshot_integrity: None,
            rebuild_required: false,
        };
        let value = serde_json::to_value(RelationHealthPayload::from(&info))
            .expect("relation health payload serializes");
        assert_eq!(value["active_epoch"], serde_json::json!(7));
        assert_eq!(value["relation_rebuilding"], serde_json::json!(true));
        assert_eq!(value["runtime_epoch"], serde_json::json!(7));
        assert_eq!(value["rebuild_required"], serde_json::json!(false));

        info.relation_rebuilding = false;
        let value = serde_json::to_value(RelationHealthPayload::from(&info))
            .expect("relation health payload serializes");
        assert_eq!(value["relation_rebuilding"], serde_json::json!(false));
    }

    #[test]
    fn health_payload_keeps_null_relation_when_unavailable() {
        let payload = HealthPayload {
            project_id: 3,
            metadata_store_configured: true,
            bm25_enabled: false,
            relation: None,
        };
        let value = serde_json::to_value(payload).expect("health payload serializes");
        assert_eq!(value["project_id"], serde_json::json!(3));
        assert_eq!(value["metadata_store_configured"], serde_json::json!(true));
        assert_eq!(value["bm25_enabled"], serde_json::json!(false));
        assert!(value["relation"].is_null());
    }
}
