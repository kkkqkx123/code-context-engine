//! Entity relation tools (callees, callers, call chain) for the MCP surface.
//!
//! All three tools delegate to the shared relation service, so the call-domain
//! filter, seed resolution and pagination are the same ones the HTTP surface
//! uses.

use cce_server_shared::context::SharedContext;
use cce_server_shared::services::relation::{self, CallDirection, RelationFilterSpec};
use rmcp::model::CallToolResult;
use serde::Deserialize;
use serde_json::Value;
use serde_json::json;
use std::sync::Arc;

use cce_types::error_codes;

use super::support::{relation_tool_error, tool_failure_with_field, tool_success};

/// Arguments identifying an entity by ID.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EntityArgs {
    /// Project ID the entity belongs to (required).
    #[schemars(range(min = 1))]
    pub project_id: i64,
    /// Stable symbol ID or symbol seed (for example `sym_…` or `path#name`).
    #[schemars(length(min = 1))]
    pub entity_id: String,
    /// Pagination offset for callees/callers listing (default 0).
    #[serde(default)]
    pub offset: Option<usize>,
    /// Pagination limit for callees/callers listing (default 20, range 1..=200).
    #[serde(default)]
    #[schemars(range(min = 1, max = 200))]
    pub limit: Option<usize>,
}

/// Arguments for call-chain traversal.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CallChainArgs {
    /// Project ID the entity belongs to (required).
    #[schemars(range(min = 1))]
    pub project_id: i64,
    /// Stable symbol ID or symbol seed (for example `sym_…` or `path#name`).
    #[schemars(length(min = 1))]
    pub entity_id: String,
    /// Traversal direction: `"forward"` (callees, default) or `"backward"` (callers).
    #[serde(default)]
    #[schemars(extend("enum" = ["forward", "backward"]))]
    pub direction: Option<String>,
    /// Maximum traversal depth (default 3, at least 1, capped by project config).
    #[serde(default)]
    #[schemars(range(min = 1))]
    pub max_depth: Option<usize>,
    /// Pagination offset into the chain nodes (default 0).
    #[serde(default)]
    pub offset: Option<usize>,
    /// Pagination limit for chain nodes (default 20, range 1..=200).
    #[serde(default)]
    #[schemars(range(min = 1, max = 200))]
    pub limit: Option<usize>,
}

fn call_options(
    limit: Option<usize>,
    offset: Option<usize>,
) -> cce_orchestrator::query::RelationQueryOptions {
    RelationFilterSpec {
        include_external: false,
        ..RelationFilterSpec::default()
    }
    .into_options(1, offset.unwrap_or(0), limit.unwrap_or(20))
}

/// Run the entity callees tool call.
pub async fn entity_callees(
    state: &Arc<SharedContext>,
    args: EntityArgs,
) -> Result<CallToolResult, rmcp::ErrorData> {
    let options = call_options(args.limit, args.offset);
    let edges = match relation::callees(state, args.project_id, &args.entity_id, &options).await {
        Ok(edges) => edges,
        Err(error) => return relation_tool_error("entity_callees", &error),
    };
    let items: Vec<Value> = edges
        .items
        .iter()
        .map(|edge| {
            json!({
                "caller": edge.caller.stable_id,
                "caller_name": edge.caller.name,
                "caller_file_path": edge.caller.file_path,
                "callee_id": edge.callee.as_ref().map(|entity| entity.stable_id.clone()),
                "callee_name": edge.target_name,
                "callee_file_path": edge.callee.as_ref().map(|entity| entity.file_path.as_str()),
                "relation_type": edge.relation_type,
                "is_external": edge.is_external,
                "call_line": edge.start_line as usize + 1,
            })
        })
        .collect();
    let returned = items.len();
    Ok(tool_success(json!({
        "entity_id": edges.subject.stable_id,
        "relation_epoch": edges.stamp.relation_epoch,
        "relation_info": edges.stamp.stale,
        "total": edges.total,
        "returned": returned,
        "callees": items,
    })))
}

/// Run the entity callers tool call.
pub async fn entity_callers(
    state: &Arc<SharedContext>,
    args: EntityArgs,
) -> Result<CallToolResult, rmcp::ErrorData> {
    let options = call_options(args.limit, args.offset);
    let edges = match relation::callers(state, args.project_id, &args.entity_id, &options).await {
        Ok(edges) => edges,
        Err(error) => return relation_tool_error("entity_callers", &error),
    };
    let items: Vec<Value> = edges
        .items
        .iter()
        .map(|edge| {
            json!({
                "caller": edge.caller.stable_id,
                "caller_name": edge.caller.name,
                "caller_file_path": edge.caller.file_path,
                "relation_type": edge.relation_type,
                "is_external": edge.is_external,
                "call_line": edge.start_line as usize + 1,
            })
        })
        .collect();
    let returned = items.len();
    Ok(tool_success(json!({
        "entity_id": edges.subject.stable_id,
        "relation_epoch": edges.stamp.relation_epoch,
        "relation_info": edges.stamp.stale,
        "total": edges.total,
        "returned": returned,
        "callers": items,
    })))
}

/// Run the call chain traversal tool call.
pub async fn call_chain(
    state: &Arc<SharedContext>,
    args: CallChainArgs,
) -> Result<CallToolResult, rmcp::ErrorData> {
    let direction = match args.direction.as_deref() {
        None => CallDirection::Forward,
        Some(raw) => match CallDirection::parse(raw) {
            Some(direction) => direction,
            None => {
                return Ok(tool_failure_with_field(
                    error_codes::INVALID_REQUEST,
                    "direction must be 'forward' or 'backward'".to_string(),
                    "direction",
                ));
            }
        },
    };
    let max_depth = args.max_depth.unwrap_or(3);
    if max_depth == 0 {
        return Ok(tool_failure_with_field(
            error_codes::INVALID_INPUT,
            "max_depth must be at least 1".to_string(),
            "max_depth",
        ));
    }
    let mut options = RelationFilterSpec {
        include_external: false,
        ..RelationFilterSpec::default()
    }
    .into_options(
        max_depth,
        args.offset.unwrap_or(0),
        args.limit.unwrap_or(20),
    );
    options.relation_domains = vec!["call".to_string()];
    let page =
        match relation::call_chain(state, args.project_id, &args.entity_id, direction, options)
            .await
        {
            Ok(page) => page,
            Err(error) => return relation_tool_error("call_chain", &error),
        };
    let items: Vec<Value> = page
        .items
        .iter()
        .map(|node| {
            json!({
                "function_id": node.entity.stable_id,
                "function_name": node.entity.name,
                "file_path": node.entity.file_path,
                "is_external": false,
                "depth": node.depth,
                "relation_type": node.relation_type,
                "call_line": node.call_line,
            })
        })
        .collect();
    let returned = items.len();
    Ok(tool_success(json!({
        "entity_id": page.function.stable_id,
        "direction": direction.label(),
        "max_depth": page.max_depth,
        "offset": args.offset.unwrap_or(0),
        "total": page.total,
        "returned": returned,
        "nodes": items,
        "relation_epoch": page.stamp.relation_epoch,
        "relation_info": page.stamp.stale,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn call_chain_args_default_to_forward_depth_three() {
        let args: CallChainArgs =
            serde_json::from_value(serde_json::json!({"project_id": 1, "entity_id": "sym_a"}))
                .expect("minimal args deserialize");
        assert!(args.direction.is_none());
        assert_eq!(args.max_depth.unwrap_or(3), 3);
    }

    #[test]
    fn call_chain_args_reject_unknown_fields() {
        let parsed = serde_json::from_value::<CallChainArgs>(
            serde_json::json!({"project_id": 1, "entity_id": "sym_a", "maxDepth": 4}),
        );
        assert!(parsed.is_err());
    }
}
