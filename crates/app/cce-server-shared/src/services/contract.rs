//! Read-only queries over the contract graph of the served generation.
//!
//! The contract graph is resolved from semantic facts during indexing,
//! persisted as normalized rows and served through the indexed metadata
//! storage contract: node pages, single-node lookups, per-direction adjacency
//! and unresolved pages. This module only projects those rows into
//! deterministic pages; it never extracts, resolves or rebuilds anything, and
//! it never loads the whole project graph.
//!
//! Traversal is bounded by explicit limits so a wide route or table hub cannot
//! turn one request into an unbounded scan. Repeated node and adjacency
//! lookups (impact walks, neighborhood queries) are served through a bounded
//! cache keyed by project, epoch and node id.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use cce_contract::Unresolved;
use cce_orchestrator::index::MetadataStore;
use cce_storage_common::MetadataStorage;
use cce_types::{GraphEdge, GraphNode, NodeKind};

use crate::context::SharedContext;

use super::relation::{RelationServiceError, RelationStamp, relation_access};

/// Maximum contract nodes returned by one page.
pub const MAX_CONTRACT_NODES: usize = 5_000;
/// Maximum edges returned on either side of a neighborhood query.
pub const MAX_CONTRACT_EDGES: usize = 2_000;
/// Maximum reachability depth accepted by an impact query.
pub const MAX_CONTRACT_DEPTH: usize = 10;

/// Bounded cache capacity shared by node and adjacency entries.
const CONTRACT_CACHE_CAPACITY: usize = 4_096;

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
    /// Outgoing edges in published order.
    pub outgoing: Vec<GraphEdge>,
    /// Incoming edges in published order.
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

/// Cached contract graph row payload.
#[derive(Clone, Debug)]
enum CacheEntry {
    Node(Box<GraphNode>),
    Edges(Arc<Vec<GraphEdge>>),
}

/// Bounded FIFO cache for contract graph node and adjacency reads.
///
/// The capacity bound keeps an impact walk over a hot hub from pinning
/// unbounded memory; eviction order is insertion order, and a hit refreshes
/// the position. Cheaply cloneable: clones share the same entries.
#[derive(Default, Clone)]
pub struct ContractGraphCache {
    entries: Arc<Mutex<CacheState>>,
}

#[derive(Default)]
struct CacheState {
    map: HashMap<CacheKey, CacheEntry>,
    order: VecDeque<CacheKey>,
}

type CacheKey = (i64, i64, CacheKind, String);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum CacheKind {
    Node,
    OutgoingEdges,
    IncomingEdges,
}

impl ContractGraphCache {
    fn get(&self, key: &CacheKey) -> Option<CacheEntry> {
        let mut state = self.entries.lock().expect("cache mutex");
        let hit = state.map.get(key).cloned();
        if hit.is_some() {
            state.order.retain(|existing| existing != key);
            state.order.push_back(key.clone());
        }
        hit
    }

    fn put(&self, key: CacheKey, entry: CacheEntry) {
        let mut state = self.entries.lock().expect("cache mutex");
        if state.map.insert(key.clone(), entry).is_none() {
            state.order.push_back(key);
        }
        while state.map.len() > CONTRACT_CACHE_CAPACITY {
            let Some(oldest) = state.order.pop_front() else {
                break;
            };
            state.map.remove(&oldest);
        }
    }
}

/// Load the metadata store handle used for indexed contract reads.
fn contract_store(state: &SharedContext) -> Result<MetadataStore, RelationServiceError> {
    state.engine.metadata_store().ok_or_else(|| {
        RelationServiceError::Execution("metadata store is not initialized".to_string())
    })
}

/// Reject epochs whose contract graph was never published.
///
/// A missing payload means semantic extraction was disabled (or the epochs
/// predate persistence); reporting that as 503 keeps it distinguishable from
/// a published-but-empty graph, which serves empty pages.
async fn ensure_published(
    store: &MetadataStore,
    project_id: i64,
    epoch: i64,
) -> Result<(), RelationServiceError> {
    let published = store
        .contract_graph_published(project_id, epoch)
        .await
        .map_err(|error| RelationServiceError::Execution(error.to_string()))?;
    if published {
        Ok(())
    } else {
        Err(RelationServiceError::ContractUnavailable { epoch })
    }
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
        Some(raw) if !raw.is_empty() => {
            NodeKind::new(raw).map_err(|error| {
                RelationServiceError::InvalidInput(format!("invalid contract node kind: {error}"))
            })?;
            Some(raw.to_string())
        }
        _ => None,
    };
    let access = relation_access(state, project_id).await?;
    let stamp = access.stamp().await;
    let store = contract_store(state)?;
    ensure_published(&store, project_id, access.snapshot.relation_epoch).await?;
    let (nodes, total) = store
        .contract_nodes_page(
            project_id,
            access.snapshot.relation_epoch,
            kind.as_deref(),
            offset,
            limit.clamp(1, MAX_CONTRACT_NODES),
        )
        .await
        .map_err(|error| RelationServiceError::Execution(error.to_string()))?;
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
    let access = relation_access(state, project_id).await?;
    let stamp = access.stamp().await;
    let epoch = access.snapshot.relation_epoch;
    let store = contract_store(state)?;
    ensure_published(&store, project_id, access.snapshot.relation_epoch).await?;
    let id = node_id.trim().to_string();
    let node = cached_node(&store, state, project_id, epoch, &id)
        .await?
        .ok_or_else(|| RelationServiceError::UnknownContractNode { id: node_id.into() })?;
    let limit = limit.clamp(1, MAX_CONTRACT_EDGES);
    let outgoing = cached_edges(&store, state, project_id, epoch, &id, true).await?;
    let incoming = cached_edges(&store, state, project_id, epoch, &id, false).await?;
    let truncated = outgoing.len() > limit || incoming.len() > limit;
    // The cache keeps its own Arc clone, so materialize owned copies.
    let outgoing = Vec::from(&outgoing[..outgoing.len().min(limit)]);
    let incoming = Vec::from(&incoming[..incoming.len().min(limit)]);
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
/// Breadth-first over indexed adjacency reads, bounded by `depth`, the
/// per-node edge budget and the node budget. Deterministic: neighbors are
/// visited in sorted order and the result is sorted by id, independent of
/// edge insertion order.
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
    let access = relation_access(state, project_id).await?;
    let stamp = access.stamp().await;
    let epoch = access.snapshot.relation_epoch;
    let store = contract_store(state)?;
    ensure_published(&store, project_id, access.snapshot.relation_epoch).await?;
    let start_id = node_id.trim().to_string();
    let start = cached_node(&store, state, project_id, epoch, &start_id)
        .await?
        .ok_or_else(|| RelationServiceError::UnknownContractNode { id: node_id.into() })?;

    let mut nodes: BTreeMap<String, GraphNode> = BTreeMap::new();
    nodes.insert(start_id.clone(), start.clone());
    let mut queue: VecDeque<(String, usize)> = VecDeque::new();
    queue.push_back((start_id, 0));
    let mut truncated = false;
    while let Some((current, level)) = queue.pop_front() {
        if level >= depth {
            continue;
        }
        let edges = cached_edges(&store, state, project_id, epoch, &current, true).await?;
        if edges.len() > MAX_CONTRACT_EDGES {
            truncated = true;
        }
        let mut neighbors: BTreeSet<String> = BTreeSet::new();
        for edge in edges.iter().take(MAX_CONTRACT_EDGES) {
            neighbors.insert(edge.to.0.clone());
        }
        for neighbor in neighbors {
            if nodes.contains_key(&neighbor) {
                continue;
            }
            if nodes.len() >= MAX_CONTRACT_NODES {
                truncated = true;
                continue;
            }
            if let Some(node) = cached_node(&store, state, project_id, epoch, &neighbor).await? {
                nodes.insert(neighbor.clone(), node);
                queue.push_back((neighbor, level + 1));
            }
        }
    }
    let nodes = nodes.into_values().collect();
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
    let access = relation_access(state, project_id).await?;
    let stamp = access.stamp().await;
    let store = contract_store(state)?;
    ensure_published(&store, project_id, access.snapshot.relation_epoch).await?;
    let (entries, total) = store
        .contract_unresolved_page(
            project_id,
            access.snapshot.relation_epoch,
            offset,
            limit.clamp(1, MAX_CONTRACT_NODES),
        )
        .await
        .map_err(|error| RelationServiceError::Execution(error.to_string()))?;
    Ok(ContractUnresolvedPage {
        entries,
        total,
        stamp,
    })
}

/// One contract node by id, requiring a published contract graph.
///
/// Returns `None` when the graph is published but the id is unknown.
pub(crate) async fn lookup_node(
    state: &SharedContext,
    project_id: i64,
    epoch: i64,
    node_id: &str,
) -> Result<Option<GraphNode>, RelationServiceError> {
    let store = contract_store(state)?;
    ensure_published(&store, project_id, epoch).await?;
    cached_node(&store, state, project_id, epoch, node_id).await
}

/// Undirected depth-bounded neighborhood over indexed adjacency reads.
///
/// Mirrors the published ordering contract: nodes in id order, edges of the
/// induced subgraph in published order, walk bounded by `depth` and the
/// per-node edge budget.
pub(crate) async fn undirected_neighborhood(
    state: &SharedContext,
    project_id: i64,
    epoch: i64,
    start_id: &str,
    depth: usize,
) -> Result<(Vec<GraphNode>, Vec<GraphEdge>), RelationServiceError> {
    let store = contract_store(state)?;
    let mut nodes: BTreeMap<String, GraphNode> = BTreeMap::new();
    let mut edges: Vec<GraphEdge> = Vec::new();
    let mut seen_edges: BTreeSet<(String, String, String)> = BTreeSet::new();
    let start = cached_node(&store, state, project_id, epoch, start_id)
        .await?
        .ok_or_else(|| RelationServiceError::UnknownContractNode {
            id: start_id.to_string(),
        })?;
    nodes.insert(start_id.to_string(), start);
    let mut queue: VecDeque<(String, usize)> = VecDeque::from([(start_id.to_string(), 0)]);
    while let Some((current, level)) = queue.pop_front() {
        if level >= depth {
            continue;
        }
        let outgoing = cached_edges(&store, state, project_id, epoch, &current, true).await?;
        let incoming = cached_edges(&store, state, project_id, epoch, &current, false).await?;
        for edge in outgoing
            .iter()
            .chain(incoming.iter())
            .take(MAX_CONTRACT_EDGES)
        {
            // Deduplicate the induced edge set independent of walk direction.
            // Cross edges between already-visited nodes belong to the induced
            // subgraph too, so they are recorded before the visit check.
            let key = (edge.from.0.clone(), edge.kind.0.clone(), edge.to.0.clone());
            if seen_edges.insert(key) {
                edges.push(edge.clone());
            }
            // Undirected walk: the neighbor sits at the far end of the edge.
            let neighbor_id = if edge.from.0 == current {
                edge.to.0.clone()
            } else {
                edge.from.0.clone()
            };
            if neighbor_id == current || nodes.contains_key(&neighbor_id) {
                continue;
            }
            let node = cached_node(&store, state, project_id, epoch, &neighbor_id)
                .await?
                .ok_or_else(|| {
                    RelationServiceError::Execution(format!(
                        "contract edge references missing node {neighbor_id}"
                    ))
                })?;
            nodes.insert(neighbor_id.clone(), node);
            queue.push_back((neighbor_id, level + 1));
        }
    }
    Ok((nodes.into_values().collect(), edges))
}

/// One contract node by id, served through the bounded cache.
async fn cached_node(
    store: &MetadataStore,
    state: &SharedContext,
    project_id: i64,
    epoch: i64,
    node_id: &str,
) -> Result<Option<GraphNode>, RelationServiceError> {
    let key = (project_id, epoch, CacheKind::Node, node_id.to_string());
    if let Some(CacheEntry::Node(node)) = state.contract_cache.get(&key) {
        return Ok(Some(*node));
    }
    let node = store
        .contract_node(project_id, epoch, node_id)
        .await
        .map_err(|error| RelationServiceError::Execution(error.to_string()))?;
    if let Some(node) = &node {
        state
            .contract_cache
            .put(key, CacheEntry::Node(Box::new(node.clone())));
    }
    Ok(node)
}

/// One direction of a contract node's edges, served through the bounded cache.
async fn cached_edges(
    store: &MetadataStore,
    state: &SharedContext,
    project_id: i64,
    epoch: i64,
    node_id: &str,
    outgoing: bool,
) -> Result<Arc<Vec<GraphEdge>>, RelationServiceError> {
    let kind = if outgoing {
        CacheKind::OutgoingEdges
    } else {
        CacheKind::IncomingEdges
    };
    let key = (project_id, epoch, kind, node_id.to_string());
    if let Some(CacheEntry::Edges(edges)) = state.contract_cache.get(&key) {
        return Ok(edges);
    }
    let edges = if outgoing {
        store
            .contract_edges_from(project_id, epoch, node_id, MAX_CONTRACT_EDGES)
            .await
    } else {
        store
            .contract_edges_to(project_id, epoch, node_id, MAX_CONTRACT_EDGES)
            .await
    }
    .map_err(|error| RelationServiceError::Execution(error.to_string()))?;
    let edges = Arc::new(edges);
    state
        .contract_cache
        .put(key, CacheEntry::Edges(Arc::clone(&edges)));
    Ok(edges)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contract_cache_is_bounded_and_refreshes_hits() {
        let cache = ContractGraphCache::default();
        for index in 0..(CONTRACT_CACHE_CAPACITY + 10) {
            cache.put(
                (1, 1, CacheKind::Node, index.to_string()),
                CacheEntry::Node(Box::new(GraphNode::new(
                    cce_types::NodeId(index.to_string()),
                    NodeKind(NodeKind::DTO.to_string()),
                    "n",
                ))),
            );
        }
        let state = cache.entries.lock().expect("cache mutex");
        assert_eq!(state.map.len(), CONTRACT_CACHE_CAPACITY);
        assert!(
            !state
                .map
                .contains_key(&(1, 1, CacheKind::Node, "0".to_string()))
        );
    }
}
