//! Graph pagination.

use std::collections::HashSet;

use super::super::model::{
    GraphEdge, GraphFilter, GraphNode, GraphPagination, PagedSubGraph, SubGraph,
};

pub(crate) fn paginate_graph(
    graph: SubGraph,
    filter: &GraphFilter,
    pagination: GraphPagination,
) -> PagedSubGraph {
    let filtered_edges: Vec<GraphEdge> = graph
        .edges
        .into_iter()
        .filter(|edge| filter.matches_edge(edge))
        .collect();
    let total_nodes = graph.nodes.len();
    let total_edges = filtered_edges.len();
    let nodes: Vec<GraphNode> = graph
        .nodes
        .into_iter()
        .skip(pagination.offset)
        .take(pagination.limit)
        .collect();
    let surviving: HashSet<&str> = nodes.iter().map(|node| node.id.as_str()).collect();
    let edges: Vec<GraphEdge> = filtered_edges
        .into_iter()
        .filter(|edge| {
            surviving.contains(edge.source.as_str()) && surviving.contains(edge.target.as_str())
        })
        .collect();
    PagedSubGraph {
        nodes,
        edges,
        total_nodes,
        total_edges,
    }
}
