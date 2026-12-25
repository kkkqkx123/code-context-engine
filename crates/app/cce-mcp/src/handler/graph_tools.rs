//! Read-only graph tools for the MCP surface.
//!
//! `graph_module` exposes one file's module relations (imports, exports,
//! caller files), `graph_ego` the bounded neighborhood of one entity, and
//! `graph_trace` one cross-graph trace from a contract node or symbol seed.
//! All delegate to the shared graph service the HTTP surface uses; tool
//! exposure stays governed by the configured allow-list.

use std::sync::Arc;

use cce_server_shared::context::SharedContext;
use cce_server_shared::services::graph::{
    self, GraphDirectionSpec, GraphFilterSpec, GraphPageSpec,
};
use cce_types::error_codes;
use rmcp::model::CallToolResult;
use serde::Deserialize;

use super::support::{relation_tool_error, tool_failure, tool_success};

/// Arguments for the file module relations tool.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct GraphModuleArgs {
    /// Project ID the file belongs to (required).
    #[schemars(range(min = 1))]
    pub project_id: i64,
    /// Project-relative file path.
    #[schemars(length(min = 1))]
    pub file: String,
}

/// Arguments for the ego neighborhood tool.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct GraphEgoArgs {
    /// Project ID the entity belongs to (required).
    #[schemars(range(min = 1))]
    pub project_id: i64,
    /// Stable symbol ID (for example `sym_…`).
    #[schemars(length(min = 1))]
    pub entity_id: String,
    /// Traversal depth (default 2, minimum 1, capped by the project max call depth).
    #[serde(default)]
    #[schemars(range(min = 1))]
    pub depth: Option<usize>,
    /// Direction: `out`, `in`, or `both` (default `both`).
    #[serde(default)]
    #[schemars(extend("enum" = ["out", "in", "both"]))]
    pub direction: Option<String>,
    /// Pagination offset (default 0).
    #[serde(default)]
    pub offset: Option<usize>,
    /// Pagination limit (default 2000, minimum 1).
    #[serde(default)]
    #[schemars(range(min = 1))]
    pub limit: Option<usize>,
    /// Relation domains to keep (call, dependency, structural, ...).
    #[serde(default)]
    pub domains: Option<Vec<String>>,
    /// Exact relation types to keep.
    #[serde(default)]
    pub relation_types: Option<Vec<String>>,
    /// Whether to include edges pointing outside the project (default false).
    #[serde(default)]
    pub include_external: Option<bool>,
}

/// Run the file module relations tool call.
pub async fn graph_module(
    state: &Arc<SharedContext>,
    args: GraphModuleArgs,
) -> Result<CallToolResult, rmcp::ErrorData> {
    match graph::module(state, args.project_id, &args.file).await {
        Ok(view) => Ok(tool_success(cce_api::models::GraphModuleResponse {
            relation: view.stamp.meta(),
            file: view.file,
            exports: view.exports,
            caller_files: view.caller_files,
            imports: view
                .imports
                .into_iter()
                .map(|edge| cce_api::models::ModuleRelation {
                    entity_id: edge.entity_id,
                    target: edge.target,
                    relation: edge.relation,
                    domain: edge.domain,
                })
                .collect(),
        })),
        Err(error) => relation_tool_error("graph_module", &error),
    }
}

/// Run the ego neighborhood tool call.
pub async fn graph_ego(
    state: &Arc<SharedContext>,
    args: GraphEgoArgs,
) -> Result<CallToolResult, rmcp::ErrorData> {
    let direction = match args.direction.as_deref() {
        None => GraphDirectionSpec::Both,
        Some(raw) => match GraphDirectionSpec::parse(raw) {
            Some(direction) => direction,
            None => {
                return Ok(tool_failure(
                    error_codes::INVALID_INPUT,
                    "direction must be one of in, out, or both".to_string(),
                ));
            }
        },
    };
    if args.depth == Some(0) {
        return Ok(tool_failure(
            error_codes::INVALID_INPUT,
            "depth must be at least 1".to_string(),
        ));
    }
    if args.limit == Some(0) {
        return Ok(tool_failure(
            error_codes::INVALID_INPUT,
            "limit must be at least 1".to_string(),
        ));
    }
    let filter = GraphFilterSpec {
        domains: normalize_list(args.domains),
        relation_types: normalize_list(args.relation_types),
        include_external: args.include_external.unwrap_or(false),
    };
    let page = GraphPageSpec {
        offset: args.offset.unwrap_or(0),
        limit: args
            .limit
            .unwrap_or(cce_api::models::DEFAULT_GRAPH_PAGE_LIMIT),
    };
    match graph::ego(
        state,
        args.project_id,
        &args.entity_id,
        args.depth.unwrap_or(2),
        direction,
        &filter,
        page,
    )
    .await
    {
        Ok(view) => {
            let truncated = view.truncated();
            match graph::to_wire_graph(view.nodes, view.edges) {
                Ok((nodes, edges)) => Ok(tool_success(cce_api::models::GraphSubgraphResponse {
                    relation: view.stamp.meta(),
                    nodes,
                    edges,
                    total_nodes: view.total_nodes,
                    total_edges: view.total_edges,
                    truncated,
                })),
                Err(message) => Ok(tool_failure(error_codes::INTERNAL_ERROR, message)),
            }
        }
        Err(error) => relation_tool_error("graph_ego", &error),
    }
}

/// Arguments for the cross-graph trace tool.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct GraphTraceArgs {
    /// Project ID the node belongs to (required).
    #[schemars(range(min = 1))]
    pub project_id: i64,
    /// Contract node ID or symbol seed (stable symbol id, scoped name,
    /// optionally file-qualified).
    #[schemars(length(min = 1))]
    pub node: String,
    /// Traversal depth applied to both graphs (default 3, minimum 1).
    #[serde(default)]
    #[schemars(range(min = 1))]
    pub depth: Option<usize>,
    /// Relation domains for the symbol expansion.
    #[serde(default)]
    pub domains: Option<Vec<String>>,
    /// Whether to include edges pointing outside the project (default false).
    #[serde(default)]
    pub include_external: Option<bool>,
}

/// Run the cross-graph trace tool call.
pub async fn graph_trace(
    state: &Arc<SharedContext>,
    args: GraphTraceArgs,
) -> Result<CallToolResult, rmcp::ErrorData> {
    if args.depth == Some(0) {
        return Ok(tool_failure(
            error_codes::INVALID_INPUT,
            "depth must be at least 1".to_string(),
        ));
    }
    let filter = GraphFilterSpec {
        domains: normalize_list(args.domains),
        relation_types: Vec::new(),
        include_external: args.include_external.unwrap_or(false),
    };
    match graph::trace(
        state,
        args.project_id,
        &args.node,
        args.depth.unwrap_or(3),
        &filter,
    )
    .await
    {
        Ok(view) => {
            let stamp = view.stamp;
            match graph::to_wire_graph(view.nodes, view.edges) {
                Ok((nodes, edges)) => Ok(tool_success(cce_api::models::GraphTraceResponse {
                    relation: stamp.meta(),
                    nodes,
                    edges,
                    unresolved: view
                        .unresolved
                        .into_iter()
                        .map(|entry| cce_api::models::ContractUnresolved {
                            subject: entry.subject,
                            kind: entry.kind,
                            reason: entry.reason,
                            file: entry.file,
                        })
                        .collect(),
                })),
                Err(message) => Ok(tool_failure(error_codes::INTERNAL_ERROR, message)),
            }
        }
        Err(error) => relation_tool_error("graph_trace", &error),
    }
}

/// Normalize a repeated wire list: trim, lowercase, drop blanks.
fn normalize_list(values: Option<Vec<String>>) -> Vec<String> {
    values
        .unwrap_or_default()
        .into_iter()
        .map(|value| value.trim().to_lowercase())
        .filter(|value| !value.is_empty())
        .collect()
}
