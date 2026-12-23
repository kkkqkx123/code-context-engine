//! Contract graph handlers.
//!
//! These endpoints project the contract graph published with the active
//! relation generation: nodes by kind, one node with its incident edges,
//! forward impact, and unresolved references. Every handler decodes wire
//! parameters and delegates to the shared contract service.

use cce_api::models::{
    ContractEdge, ContractEvidence, ContractImpactQuery, ContractNeighborhoodQuery, ContractNode,
    ContractNodesQuery, ContractUnresolved, ContractUnresolvedQuery, ErrorResponse,
    GraphContractImpactResponse, GraphContractNeighborhoodResponse, GraphContractNodesResponse,
    GraphContractUnresolvedResponse,
};
use cce_server_shared::services::contract;
use cce_types::Confidence;

use crate::api::extract::{Path, Query as QueryParams};
use crate::api::response::{ApiResult, relation_error};
use axum::extract::State;

fn convert_node(node: cce_types::GraphNode) -> ContractNode {
    ContractNode {
        id: node.id.0,
        stable_id: node.stable_id,
        kind: node.kind.0,
        subtype: node.subtype,
        name: node.name,
        file: node.file,
        source_location: node
            .span
            .map(|span| format!("L{}", span.start_position.row + 1)),
        parent: node.parent.map(|id| id.0),
        attrs: node.attrs,
    }
}

fn confidence_label(confidence: Confidence) -> String {
    match confidence {
        Confidence::Extracted => "extracted",
        Confidence::Inferred => "inferred",
        Confidence::Heuristic => "heuristic",
    }
    .to_string()
}

fn convert_edge(edge: cce_types::GraphEdge) -> ContractEdge {
    ContractEdge {
        source: edge.from.0,
        target: edge.to.0,
        kind: edge.kind.0,
        confidence: confidence_label(edge.confidence),
        evidence: edge
            .evidence
            .into_iter()
            .map(|evidence| ContractEvidence {
                file: evidence.file,
                symbol: evidence.symbol,
                detail: evidence.detail,
            })
            .collect(),
        attrs: edge.attrs,
    }
}

fn convert_unresolved(entry: cce_contract::Unresolved) -> ContractUnresolved {
    ContractUnresolved {
        subject: entry.subject,
        kind: entry.kind,
        reason: entry.reason,
        file: entry.file,
    }
}

/// Handle contract node listing.
#[utoipa::path(
    get, path = "/api/project/{project_id}/graph/contract/nodes", tag = "Graph",
    params(ContractNodesQuery, ("project_id" = i64, Path, description = "Project id")),
    responses(
        (status = 200, body = GraphContractNodesResponse, description = "Success"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 503, body = ErrorResponse, description = "Contract graph unavailable"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_graph_contract_nodes(
    State(state): State<cce_server_shared::context::SharedContext>,
    Path(project_id): Path<i64>,
    QueryParams(params): QueryParams<ContractNodesQuery>,
) -> ApiResult<GraphContractNodesResponse> {
    let kind = (!params.kind.trim().is_empty()).then(|| params.kind.trim());
    match contract::nodes(&state, project_id, kind, params.offset, params.limit).await {
        Ok(page) => ApiResult::Success(GraphContractNodesResponse {
            success: true,
            relation_epoch: page.stamp.relation_epoch,
            nodes: page.nodes.into_iter().map(convert_node).collect(),
            total_nodes: page.total,
            relation_info: page.stamp.stale,
        }),
        Err(error) => ApiResult::Error(relation_error(error)),
    }
}

/// Handle one contract node with its incident edges.
#[utoipa::path(
    get, path = "/api/project/{project_id}/graph/contract/node", tag = "Graph",
    params(ContractNeighborhoodQuery, ("project_id" = i64, Path, description = "Project id")),
    responses(
        (status = 200, body = GraphContractNeighborhoodResponse, description = "Success"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Unknown contract node"),
        (status = 503, body = ErrorResponse, description = "Contract graph unavailable"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_graph_contract_node(
    State(state): State<cce_server_shared::context::SharedContext>,
    Path(project_id): Path<i64>,
    QueryParams(params): QueryParams<ContractNeighborhoodQuery>,
) -> ApiResult<GraphContractNeighborhoodResponse> {
    match contract::neighborhood(&state, project_id, &params.node, params.limit).await {
        Ok(view) => ApiResult::Success(GraphContractNeighborhoodResponse {
            success: true,
            relation_epoch: view.stamp.relation_epoch,
            node: convert_node(view.node),
            outgoing: view.outgoing.into_iter().map(convert_edge).collect(),
            incoming: view.incoming.into_iter().map(convert_edge).collect(),
            truncated: view.truncated,
            relation_info: view.stamp.stale,
        }),
        Err(error) => ApiResult::Error(relation_error(error)),
    }
}

/// Handle forward contract impact analysis.
#[utoipa::path(
    get, path = "/api/project/{project_id}/graph/contract/impact", tag = "Graph",
    params(ContractImpactQuery, ("project_id" = i64, Path, description = "Project id")),
    responses(
        (status = 200, body = GraphContractImpactResponse, description = "Success"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Unknown contract node"),
        (status = 503, body = ErrorResponse, description = "Contract graph unavailable"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_graph_contract_impact(
    State(state): State<cce_server_shared::context::SharedContext>,
    Path(project_id): Path<i64>,
    QueryParams(params): QueryParams<ContractImpactQuery>,
) -> ApiResult<GraphContractImpactResponse> {
    match contract::impact(&state, project_id, &params.node, params.depth).await {
        Ok(view) => ApiResult::Success(GraphContractImpactResponse {
            success: true,
            relation_epoch: view.stamp.relation_epoch,
            start: convert_node(view.start),
            nodes: view.nodes.into_iter().map(convert_node).collect(),
            truncated: view.truncated,
            relation_info: view.stamp.stale,
        }),
        Err(error) => ApiResult::Error(relation_error(error)),
    }
}

/// Handle unresolved contract reference listing.
#[utoipa::path(
    get, path = "/api/project/{project_id}/graph/contract/unresolved", tag = "Graph",
    params(ContractUnresolvedQuery, ("project_id" = i64, Path, description = "Project id")),
    responses(
        (status = 200, body = GraphContractUnresolvedResponse, description = "Success"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 503, body = ErrorResponse, description = "Contract graph unavailable"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_graph_contract_unresolved(
    State(state): State<cce_server_shared::context::SharedContext>,
    Path(project_id): Path<i64>,
    QueryParams(params): QueryParams<ContractUnresolvedQuery>,
) -> ApiResult<GraphContractUnresolvedResponse> {
    match contract::unresolved(&state, project_id, params.offset, params.limit).await {
        Ok(page) => ApiResult::Success(GraphContractUnresolvedResponse {
            success: true,
            relation_epoch: page.stamp.relation_epoch,
            unresolved: page.entries.into_iter().map(convert_unresolved).collect(),
            total: page.total,
            relation_info: page.stamp.stale,
        }),
        Err(error) => ApiResult::Error(relation_error(error)),
    }
}
