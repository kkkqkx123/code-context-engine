//! Tool service error and answer types.

use crate::context::SharedContext;
use crate::runtime::PublishedSnapshot;

#[derive(Debug, thiserror::Error)]
pub enum ToolsServiceError {
    /// A wire value or request shape is not acceptable.
    #[error("invalid request: {0}")]
    InvalidInput(String),
    /// The underlying tool failed.
    #[error("{0}")]
    Execution(String),
}

/// A relation-tool answer: the tool result plus the capability map that
/// describes the served snapshot. Availability failures carry the capability
/// map as well so transports can still render the runtime state.
#[derive(Debug, Clone)]
pub struct ToolAnswer<T> {
    pub result: Result<T, String>,
    pub relation_info: Option<serde_json::Value>,
}

/// Resolve the served snapshot and capability map for a relation tool.
pub(crate) async fn relation_tool_context(
    state: &SharedContext,
    project_id: i64,
) -> Result<
    (std::sync::Arc<PublishedSnapshot>, serde_json::Value),
    (Option<serde_json::Value>, String),
> {
    if project_id <= 0 {
        return Err((None, "Invalid project_id".to_string()));
    }
    let runtime = state
        .engine
        .get_relation_runtime(project_id)
        .await
        .map_err(|error| (None, format!("Failed to get relation runtime: {error}")))?;
    if !runtime.can_serve_queries().await {
        let info = runtime.get_capability_info().await;
        return Err((
            Some(info.to_json_map()),
            format!("Relation index not available: {:?}", info.state),
        ));
    }
    let Some(snapshot) = runtime.get_snapshot().await else {
        return Err((None, "No relation snapshot available".to_string()));
    };
    let capability = runtime.get_capability_info().await.to_json_map();
    Ok((snapshot, capability))
}
