//! Read-only queries over the contract graph of the served generation.
//!
//! The contract graph is resolved from semantic facts during indexing and
//! published together with the symbol graph. This module only projects the
//! published graph into deterministic pages: it never extracts, resolves or
//! rebuilds anything, and it never loads the whole project graph.
//!
//! Traversal is bounded by explicit limits so a wide route or table hub cannot
//! turn one request into an unbounded scan.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use cce_contract::{ContractGraph, Unresolved};
use cce_types::{GraphEdge, GraphNode, NodeId, NodeKind};

use crate::context::SharedContext;

use super::relation::{RelationServiceError, RelationStamp, relation_access};

/// Maximum contract nodes returned by one page.
pub const MAX_CONTRACT_NODES: usize = 5_000;
/// Maximum edges returned on either side of a neighborhood query.
pub const MAX_CONTRACT_EDGES: usize = 2_000;
/// Maximum reachability depth accepted by an impact query.
pub const MAX_CONTRACT_DEPTH: usize = 10;

/// One page of contract nodes of a single kind.
#[derive(Debug, Clone)]
pub struct ContractNodePage {
    pub nodes: Vec<GraphNode>,
    /// Number of matching nodes before pagination.
    pub total: usize,
    pub stamp: RelationStamp,
}

/// One contract node together with its incident edges.
#[derive(Debug, Clone)]
pub struct ContractNeighborhood {
    pub node: GraphNode,
    /// Outgoing edges in kind and target order.
    pub outgoing: Vec<GraphEdge>,
    /// Incoming edges in kind and source order.
    pub incoming: Vec<GraphEdge>,
    /// Whether the edge limit dropped any edge.
    pub truncated: bool,
    pub stamp: RelationStamp,
}

/// Forward-reachable contract nodes from one start node.
#[derive(Debug, Clone)]
pub struct ContractImpact {
    pub start: GraphNode,
    /// Reachable nodes including the start node, in id order.
    pub nodes: Vec<GraphNode>,
    /// Whether the node budget stopped the walk early.
    pub truncated: bool,
    pub stamp: RelationStamp,
}

/// One page of references the resolver could not bind.
#[derive(Debug, Clone)]
pub struct ContractUnresolvedPage {
    pub entries: Vec<Unresolved>,
    /// Number of unresolved references before pagination.
    pub total: usize,
    pub stamp: RelationStamp,
}

/// Load the contract graph of the served generation.
///
/// A generation published without semantic extraction has no contract graph;
/// reporting that explicitly is the only honest answer, because an empty page
/// would read as "no contract nodes exist".
async fn contract_graph(
    state: &SharedContext,
    project_id: i64,
) -> Result<(Arc<ContractGraph>, RelationStamp), RelationServiceError> {
    let access = relation_access(state, project_id).await?;
    let stamp = access.stamp().await;
    let graph = access.snapshot.index.contract_graph().ok_or(
        RelationServiceError::ContractUnavailable {
            epoch: stamp.relation_epoch,
        },
    )?;
    Ok((graph, stamp))
}

/// Contract nodes, optionally restricted to one kind.
pub async fn nodes(
    state: &SharedContext,
    project_id: i64,
    kind: Option<&str>,
    offset: usize,
    limit: usize,
) -> Result<ContractNodePage, RelationServiceError> {
    let kind = match kind {
        Some(raw) if !raw.is_empty() => Some(NodeKind::new(raw).map_err(|error| {
            RelationServiceError::InvalidInput(format!("invalid contract node kind: {error}"))
        })?),
        _ => None,
    };
    let (graph, stamp) = contract_graph(state, project_id).await?;
    let matching = filtered_nodes(&graph, kind.as_ref());
    let total = matching.len();
    let nodes = matching
        .into_iter()
        .skip(offset)
        .take(limit.clamp(1, MAX_CONTRACT_NODES))
        .cloned()
        .collect();
    Ok(ContractNodePage {
        nodes,
        total,
        stamp,
    })
}

/// One contract node with its incident edges.
pub async fn neighborhood(
    state: &SharedContext,
    project_id: i64,
    node_id: &str,
    limit: usize,
) -> Result<ContractNeighborhood, RelationServiceError> {
    let (graph, stamp) = contract_graph(state, project_id).await?;
    let id = NodeId(node_id.to_string());
    let node =
        graph
            .node(&id)
            .cloned()
            .ok_or_else(|| RelationServiceError::UnknownContractNode {
                id: node_id.to_string(),
            })?;
    let limit = limit.clamp(1, MAX_CONTRACT_EDGES);
    let mut outgoing: Vec<GraphEdge> = graph.edges_from(&id).cloned().collect();
    let mut incoming: Vec<GraphEdge> = graph
        .edges
        .iter()
        .filter(|edge| edge.to == id)
        .cloned()
        .collect();
    incoming.sort_by(|left, right| {
        left.kind
            .cmp(&right.kind)
            .then_with(|| left.from.cmp(&right.from))
    });
    let truncated = outgoing.len() > limit || incoming.len() > limit;
    outgoing.truncate(limit);
    incoming.truncate(limit);
    Ok(ContractNeighborhood {
        node,
        outgoing,
        incoming,
        truncated,
        stamp,
    })
}

/// Forward reachability from one contract node.
///
/// Breadth-first over published edges, bounded by `depth` and a node budget.
/// Deterministic: neighbors are visited in sorted order and the result is
/// sorted by id, independent of edge insertion order.
pub async fn impact(
    state: &SharedContext,
    project_id: i64,
    node_id: &str,
    depth: usize,
) -> Result<ContractImpact, RelationServiceError> {
    if depth == 0 || depth > MAX_CONTRACT_DEPTH {
        return Err(RelationServiceError::InvalidInput(format!(
            "depth must be between 1 and {MAX_CONTRACT_DEPTH}"
        )));
    }
    let (graph, stamp) = contract_graph(state, project_id).await?;
    let start_id = NodeId(node_id.to_string());
    let start = graph.node(&start_id).cloned().ok_or_else(|| {
        RelationServiceError::UnknownContractNode {
            id: node_id.to_string(),
        }
    })?;
    let (reachable, truncated) = walk_impact(&graph, &start_id, depth);
    let nodes = reachable
        .iter()
        .filter_map(|id| graph.node(id).cloned())
        .collect();
    Ok(ContractImpact {
        start,
        nodes,
        truncated,
        stamp,
    })
}

/// Unresolved references recorded by the resolver.
pub async fn unresolved(
    state: &SharedContext,
    project_id: i64,
    offset: usize,
    limit: usize,
) -> Result<ContractUnresolvedPage, RelationServiceError> {
    let (graph, stamp) = contract_graph(state, project_id).await?;
    let total = graph.unresolved.len();
    let entries = graph
        .unresolved
        .iter()
        .skip(offset)
        .take(limit.clamp(1, MAX_CONTRACT_NODES))
        .cloned()
        .collect();
    Ok(ContractUnresolvedPage {
        entries,
        total,
        stamp,
    })
}

/// Nodes matching an optional kind filter, in published id order.
fn filtered_nodes<'a>(graph: &'a ContractGraph, kind: Option<&NodeKind>) -> Vec<&'a GraphNode> {
    match kind {
        Some(kind) => graph
            .nodes
            .iter()
            .filter(|node| &node.kind == kind)
            .collect(),
        None => graph.nodes.iter().collect(),
    }
}

/// Breadth-first forward reachability, bounded by depth and node budget.
///
/// Returns the visited ids including the start node, sorted by id, plus a flag
/// reporting whether the node budget was hit.
fn walk_impact(graph: &ContractGraph, start: &NodeId, depth: usize) -> (BTreeSet<NodeId>, bool) {
    let mut adjacency: BTreeMap<&NodeId, Vec<&NodeId>> = BTreeMap::new();
    for edge in &graph.edges {
        adjacency.entry(&edge.from).or_default().push(&edge.to);
    }
    for neighbors in adjacency.values_mut() {
        neighbors.sort();
        neighbors.dedup();
    }
    let mut visited: BTreeSet<NodeId> = BTreeSet::new();
    let mut queue: VecDeque<(NodeId, usize)> = VecDeque::new();
    visited.insert(start.clone());
    queue.push_back((start.clone(), 0));
    let mut truncated = false;
    while let Some((current, level)) = queue.pop_front() {
        if level >= depth {
            continue;
        }
        let Some(neighbors) = adjacency.get(&current) else {
            continue;
        };
        for neighbor in neighbors {
            if !visited.insert((*neighbor).clone()) {
                continue;
            }
            if visited.len() > MAX_CONTRACT_NODES {
                truncated = true;
                break;
            }
            queue.push_back(((*neighbor).clone(), level + 1));
        }
    }
    (visited, truncated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cce_types::{Confidence, EdgeKind};

    fn graph() -> ContractGraph {
        let mut endpoint = GraphNode::new(
            NodeId("http:GET:/order/{id}".to_string()),
            NodeKind(NodeKind::HTTP_ENDPOINT.to_string()),
            "GET /order/{id}",
        );
        endpoint.stable_id = "http:GET:/order/{id}".to_string();
        let mut dto = GraphNode::new(
            NodeId("dto:OrderRespVO".to_string()),
            NodeKind(NodeKind::DTO.to_string()),
            "OrderRespVO",
        );
        dto.stable_id = "dto:OrderRespVO".to_string();
        let mut table = GraphNode::new(
            NodeId("table:order_item".to_string()),
            NodeKind(NodeKind::TABLE.to_string()),
            "order_item",
        );
        table.stable_id = "table:order_item".to_string();
        let mut nodes = vec![endpoint, dto, table];
        nodes.sort_by(|left, right| left.id.cmp(&right.id));
        let edges = vec![
            GraphEdge::new(
                NodeId("http:GET:/order/{id}".to_string()),
                NodeId("dto:OrderRespVO".to_string()),
                EdgeKind::new("dto.returns").expect("valid edge kind"),
                Confidence::Extracted,
            ),
            GraphEdge::new(
                NodeId("dto:OrderRespVO".to_string()),
                NodeId("table:order_item".to_string()),
                EdgeKind::new("sql.reads_table").expect("valid edge kind"),
                Confidence::Inferred,
            ),
        ];
        ContractGraph {
            nodes,
            edges,
            unresolved: Vec::new(),
        }
    }

    #[test]
    fn kind_filter_keeps_published_order() {
        let graph = graph();
        let dto = NodeKind(NodeKind::DTO.to_string());
        let filtered = filtered_nodes(&graph, Some(&dto));
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].name, "OrderRespVO");
    }

    #[test]
    fn impact_walk_is_depth_bounded_and_includes_the_start() {
        let graph = graph();
        let start = NodeId("http:GET:/order/{id}".to_string());
        let (one_hop, truncated) = walk_impact(&graph, &start, 1);
        assert!(!truncated);
        assert_eq!(one_hop.len(), 2);
        assert!(one_hop.contains(&start));

        let (zero_hop, _) = walk_impact(&graph, &start, 0);
        assert_eq!(zero_hop.len(), 1);
    }

    #[test]
    fn impact_walk_reaches_the_whole_chain() {
        let graph = graph();
        let start = NodeId("http:GET:/order/{id}".to_string());
        let (visited, truncated) = walk_impact(&graph, &start, MAX_CONTRACT_DEPTH);
        assert!(!truncated);
        assert_eq!(visited.len(), graph.nodes.len());
    }
}
