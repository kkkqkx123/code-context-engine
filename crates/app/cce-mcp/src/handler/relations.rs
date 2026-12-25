//! Entity relation tools (callees, callers, call chain) for the MCP surface.
//!
//! All three tools delegate to the shared relation service, so the call-domain
//! filter, seed resolution and pagination are the same ones the HTTP surface
//! uses. Responses reuse the HTTP DTOs directly.

use cce_server_shared::context::SharedContext;
use cce_server_shared::services::relation::{
    self, CallDirection, RelationFilterSpec, chain_node_wire, edge_node,
};
use rmcp::model::CallToolResult;
use serde::Deserialize;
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
    #[schemars(range(min = 1, max = cce_api::models::MAX_RELATION_LIMIT))]
    pub limit: Option<usize>,
    /// Exclude entities located in test files.
    #[serde(default)]
    pub exclude_tests: Option<bool>,
    /// Keep only entities under this directory prefix.
    #[serde(default)]
    pub directory_prefix: Option<String>,
    /// Exact file paths to exclude.
    #[serde(default)]
    pub excluded_files: Option<Vec<String>>,
    /// Coarse relation domains to keep; empty defaults to the call domain.
    #[serde(default)]
    pub domains: Option<Vec<String>>,
    /// Whether relations pointing outside the project are kept (default false).
    #[serde(default)]
    pub include_external: Option<bool>,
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
    /// Traversal direction: `"out"` (callees, default) or `"in"` (callers).
    #[serde(default)]
    #[schemars(extend("enum" = ["out", "in"]))]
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
    #[schemars(range(min = 1, max = cce_api::models::MAX_RELATION_LIMIT))]
    pub limit: Option<usize>,
    /// Exclude entities located in test files.
    #[serde(default)]
    pub exclude_tests: Option<bool>,
    /// Keep only entities under this directory prefix.
    #[serde(default)]
    pub directory_prefix: Option<String>,
    /// Exact file paths to exclude.
    #[serde(default)]
    pub excluded_files: Option<Vec<String>>,
    /// Coarse relation domains to keep; empty defaults to the call domain.
    #[serde(default)]
    pub domains: Option<Vec<String>>,
    /// Whether relations pointing outside the project are kept (default false).
    #[serde(default)]
    pub include_external: Option<bool>,
}

#[allow(clippy::too_many_arguments)]
fn filter_spec(
    exclude_tests: Option<bool>,
    directory_prefix: Option<String>,
    excluded_files: Option<Vec<String>>,
    domains: Option<Vec<String>>,
    include_external: Option<bool>,
) -> RelationFilterSpec {
    RelationFilterSpec {
        exclude_tests: exclude_tests.unwrap_or(false),
        directory_prefix,
        excluded_files: excluded_files.unwrap_or_default(),
        domains: domains.unwrap_or_default(),
        include_external: include_external.unwrap_or(false),
    }
    .with_default_call_domain()
}

fn call_options(args: &EntityArgs) -> cce_orchestrator::query::RelationQueryOptions {
    filter_spec(
        args.exclude_tests,
        args.directory_prefix.clone(),
        args.excluded_files.clone(),
        args.domains.clone(),
        args.include_external,
    )
    .into_options(
        1,
        args.offset.unwrap_or(0),
        args.limit
            .unwrap_or(cce_api::models::DEFAULT_RELATION_LIMIT),
    )
}

/// Run the entity callees tool call.
pub async fn entity_callees(
    state: &Arc<SharedContext>,
    args: EntityArgs,
) -> Result<CallToolResult, rmcp::ErrorData> {
    let options = call_options(&args);
    let edges = match relation::callees(state, args.project_id, &args.entity_id, &options).await {
        Ok(edges) => edges,
        Err(error) => return relation_tool_error("entity_callees", &error),
    };
    let callees: Vec<_> = edges
        .items
        .iter()
        .map(|edge| edge_node(edge, false))
        .collect();
    let returned = callees.len();
    Ok(tool_success(cce_api::models::FunctionCallsResponse {
        relation: edges.stamp.meta(),
        function_id: edges.subject.stable_id,
        function_name: edges.subject.name,
        callees,
        page: cce_api::models::PageMeta::from_total(edges.total, returned),
    }))
}

/// Run the entity callers tool call.
pub async fn entity_callers(
    state: &Arc<SharedContext>,
    args: EntityArgs,
) -> Result<CallToolResult, rmcp::ErrorData> {
    let options = call_options(&args);
    let edges = match relation::callers(state, args.project_id, &args.entity_id, &options).await {
        Ok(edges) => edges,
        Err(error) => return relation_tool_error("entity_callers", &error),
    };
    let callers: Vec<_> = edges
        .items
        .iter()
        .map(|edge| edge_node(edge, true))
        .collect();
    let returned = callers.len();
    Ok(tool_success(cce_api::models::FunctionCallersResponse {
        relation: edges.stamp.meta(),
        function_id: edges.subject.stable_id,
        function_name: edges.subject.name,
        callers,
        page: cce_api::models::PageMeta::from_total(edges.total, returned),
    }))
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
                    "direction must be 'out' or 'in'".to_string(),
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
    let options = filter_spec(
        args.exclude_tests,
        args.directory_prefix.clone(),
        args.excluded_files.clone(),
        args.domains.clone(),
        args.include_external,
    )
    .into_options(
        max_depth,
        args.offset.unwrap_or(0),
        args.limit
            .unwrap_or(cce_api::models::DEFAULT_RELATION_LIMIT),
    );
    let page =
        match relation::call_chain(state, args.project_id, &args.entity_id, direction, options)
            .await
        {
            Ok(page) => page,
            Err(error) => return relation_tool_error("call_chain", &error),
        };
    let call_chain: Vec<_> = page.items.into_iter().map(chain_node_wire).collect();
    let returned = call_chain.len();
    Ok(tool_success(cce_api::models::CallChainResponse {
        relation: page.stamp.meta(),
        function_id: page.function.stable_id,
        function_name: page.function.name,
        direction: direction.wire(),
        max_depth: page.max_depth,
        page: cce_api::models::PageMeta::from_total(page.total, returned),
        call_chain,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn call_chain_args_default_to_out_depth_three() {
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
