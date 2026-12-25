//! Graph retrieval handlers
//!
//! Project-scoped graph traversal over the relation snapshot: ego
//! neighborhoods, two-point paths, explicit subgraphs, connected components,
//! community partitions, full export, and file impact.
//!
//! This module keeps only wire decoding and response mapping; every traversal
//! runs in the shared graph service.

mod analysis;
mod contract;
mod traversal;

pub use analysis::{
    __path_handle_graph_cycles, __path_handle_graph_entity_impact, __path_handle_graph_impact,
    __path_handle_graph_module, __path_handle_graph_structural, handle_graph_cycles,
    handle_graph_entity_impact, handle_graph_impact, handle_graph_module, handle_graph_structural,
};
pub use contract::{
    __path_handle_graph_contract_impact, __path_handle_graph_contract_node,
    __path_handle_graph_contract_nodes, __path_handle_graph_contract_unresolved,
    handle_graph_contract_impact, handle_graph_contract_node, handle_graph_contract_nodes,
    handle_graph_contract_unresolved,
};
pub use traversal::{
    __path_handle_graph_communities, __path_handle_graph_components, __path_handle_graph_ego,
    __path_handle_graph_export, __path_handle_graph_path, __path_handle_graph_subgraph,
    __path_handle_graph_trace, handle_graph_communities, handle_graph_components, handle_graph_ego,
    handle_graph_export, handle_graph_path, handle_graph_subgraph, handle_graph_trace,
};

use cce_api::models::{ErrorResponse, GraphEdge, GraphNode};
use cce_server_shared::services::graph::{GraphFilterSpec, GraphPageSpec};
use cce_types::error_codes;

/// Normalize a repeated wire list parameter into a filter spec list.
fn normalize_list(values: &[String]) -> Vec<String> {
    values
        .iter()
        .map(|value| value.trim().to_lowercase())
        .filter(|value| !value.is_empty())
        .collect()
}

fn parse_graph_filter(
    domains: &[String],
    relation_types: &[String],
    include_external: bool,
) -> GraphFilterSpec {
    GraphFilterSpec {
        domains: normalize_list(domains),
        relation_types: normalize_list(relation_types),
        include_external,
    }
}

fn parse_graph_pagination(offset: usize, limit: usize) -> GraphPageSpec {
    GraphPageSpec { offset, limit }
}

/// Map the service graph onto wire nodes and edges.
fn convert_graph(
    nodes: Vec<cce_types::GraphNode>,
    edges: Vec<cce_types::GraphEdge>,
) -> Result<(Vec<GraphNode>, Vec<GraphEdge>), ErrorResponse> {
    cce_server_shared::services::graph::to_wire_graph(nodes, edges)
        .map_err(|msg| ErrorResponse::new(error_codes::INTERNAL_ERROR, msg))
}
