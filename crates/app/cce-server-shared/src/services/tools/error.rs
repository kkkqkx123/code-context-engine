//! Tool service error and answer types.

use crate::context::SharedContext;
use crate::runtime::PublishedSnapshot;
use cce_types::error_codes;

#[derive(Debug, thiserror::Error)]
pub enum ToolsServiceError {
    /// A wire value or request shape is not acceptable.
    #[error("invalid request: {0}")]
    InvalidInput(String),
    /// The requested project is not registered.
    #[error("project not found: {0}")]
    ProjectNotFound(String),
    /// The underlying tool failed.
    #[error("{0}")]
    Execution(String),
}

impl ToolsServiceError {
    /// Stable wire error code shared by the HTTP and MCP surfaces.
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::InvalidInput(_) => error_codes::INVALID_INPUT,
            Self::ProjectNotFound(_) => error_codes::ENTITY_NOT_FOUND,
            Self::Execution(_) => error_codes::QUERY_ERROR,
        }
    }
}

/// A structured tool failure: a stable wire code plus a human message.
///
/// Relation navigation tools report failures through `ToolAnswer` instead of
/// `ToolsServiceError` because availability failures also carry the capability
/// map; the code keeps the failure classifiable on every transport.
#[derive(Debug, Clone)]
pub struct ToolFailure {
    pub code: &'static str,
    pub message: String,
}

impl ToolFailure {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn invalid_input(message: impl Into<String>) -> Self {
        Self::new(error_codes::INVALID_INPUT, message)
    }

    pub fn unavailable(message: impl Into<String>) -> Self {
        Self::new(error_codes::SERVICE_UNAVAILABLE, message)
    }

    pub fn execution(message: impl Into<String>) -> Self {
        Self::new(error_codes::QUERY_ERROR, message)
    }
}

/// A relation-tool answer: the tool result plus the capability map that
/// describes the served snapshot. Availability failures carry the capability
/// map as well so transports can still render the runtime state.
#[derive(Debug, Clone)]
pub struct ToolAnswer<T> {
    pub result: Result<T, ToolFailure>,
    pub relation_info: Option<serde_json::Value>,
}

/// Resolve the served snapshot and capability map for a relation tool.
pub(crate) async fn relation_tool_context(
    state: &SharedContext,
    project_id: i64,
) -> Result<
    (std::sync::Arc<PublishedSnapshot>, serde_json::Value),
    (Option<serde_json::Value>, ToolFailure),
> {
    if project_id <= 0 {
        return Err((None, ToolFailure::invalid_input("Invalid project_id")));
    }
    let runtime = state
        .engine
        .get_relation_runtime(project_id)
        .await
        .map_err(|error| {
            (
                None,
                ToolFailure::unavailable(format!("Failed to get relation runtime: {error}")),
            )
        })?;
    if !runtime.can_serve_queries().await {
        let info = runtime.get_capability_info().await;
        return Err((
            Some(info.to_json_map()),
            ToolFailure::unavailable(format!("Relation index not available: {:?}", info.state)),
        ));
    }
    let Some(snapshot) = runtime.get_snapshot().await else {
        return Err((
            None,
            ToolFailure::unavailable("No relation snapshot available"),
        ));
    };
    let capability = runtime.get_capability_info().await.to_json_map();
    Ok((snapshot, capability))
}
