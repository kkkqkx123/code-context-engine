//! Graph pagination.

use std::collections::HashSet;

use super::super::model::{GraphNode, GraphPagination, PagedSubGraph, SubGraph};

/// Slice nodes and return the edges induced on that page.
///
/// All edge filtering happens at the traversal entry; this step only applies
/// node pagination and reports totals before pagination.
pub(crate) fn paginate_graph(graph: SubGraph, pagination: GraphPagination) -> PagedSubGraph {
    let total_nodes = graph.nodes.len();
    let total_edges = graph.edges.len();
    let nodes: Vec<GraphNode> = graph
        .nodes
        .into_iter()
        .skip(pagination.offset)
        .take(pagination.limit)
        .collect();
    let surviving: HashSet<&str> = nodes.iter().map(|node| node.id.as_str()).collect();
    let edges = graph
        .edges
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
