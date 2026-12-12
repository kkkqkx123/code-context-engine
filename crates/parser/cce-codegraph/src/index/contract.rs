//! Contract graph storage and queries on [`RelationIndex`].
//!
//! Semantic facts are recorded per file while the index is built. The resolved
//! contract graph is rebuilt from all recorded facts, so full builds and hot
//! updates share one code path.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use cce_contract::{ContractGraph, SemanticConfig, SemanticFact, Unresolved, resolve};
use cce_types::{GraphEdge, GraphNode, NodeId};

use crate::index::RelationIndex;

impl RelationIndex {
    /// Replace the semantic facts recorded for one file.
    pub fn record_contract_facts(&self, file: &str, facts: Vec<SemanticFact>) {
        if facts.is_empty() {
            self.contract_facts.remove(file);
        } else {
            self.contract_facts.insert(file.to_string(), facts);
        }
    }

    /// Drop semantic facts for a deleted file.
    pub fn remove_contract_facts(&self, file: &str) {
        self.contract_facts.remove(file);
    }

    /// Rebuild the contract graph from all recorded facts.
    ///
    /// Files are visited in sorted order so the resulting graph is deterministic
    /// regardless of DashMap iteration order.
    pub fn rebuild_contract_graph(&self) {
        let mut files: Vec<String> = self
            .contract_facts
            .iter()
            .map(|entry| entry.key().clone())
            .collect();
        files.sort();
        let mut facts: Vec<SemanticFact> = Vec::new();
        for file in &files {
            if let Some(entry) = self.contract_facts.get(file) {
                facts.extend(entry.value().iter().cloned());
            }
        }
        let graph = resolve(&facts, &SemanticConfig::default());
        *self.contract_graph.write() = graph;
    }

    /// Snapshot of the resolved contract graph.
    pub fn contract_graph(&self) -> ContractGraph {
        self.contract_graph.read().clone()
    }

    /// Nodes filtered by kind, sorted by id.
    pub fn contract_nodes_by_kind(&self, kind: &str) -> Vec<GraphNode> {
        let graph = self.contract_graph();
        let mut nodes: Vec<GraphNode> = graph
            .nodes
            .into_iter()
            .filter(|node| node.kind.as_str() == kind)
            .collect();
        nodes.sort_by(|left, right| left.id.cmp(&right.id));
        nodes
    }

    /// Outgoing edges of a node, sorted by kind and target.
    pub fn contract_edges_from(&self, node: &str) -> Vec<GraphEdge> {
        let target = NodeId(node.to_string());
        let graph = self.contract_graph();
        let mut edges: Vec<GraphEdge> = graph
            .edges
            .into_iter()
            .filter(|edge| edge.from == target)
            .collect();
        edges.sort_by(|left, right| {
            left.kind
                .cmp(&right.kind)
                .then_with(|| left.to.cmp(&right.to))
        });
        edges
    }

    /// Forward reachability from a node, including the start node.
    ///
    /// Breadth-first and deterministic; used by impact queries before any
    /// ranking or filtering is applied.
    pub fn contract_impact(&self, start: &str, depth: usize) -> Vec<GraphNode> {
        let graph = self.contract_graph();
        let nodes: BTreeMap<NodeId, GraphNode> = graph
            .nodes
            .into_iter()
            .map(|node| (node.id.clone(), node))
            .collect();
        let mut adjacency: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
        for edge in graph.edges {
            adjacency.entry(edge.from).or_default().push(edge.to);
        }
        for neighbors in adjacency.values_mut() {
            neighbors.sort();
            neighbors.dedup();
        }
        let start_id = NodeId(start.to_string());
        if !nodes.contains_key(&start_id) {
            return Vec::new();
        }
        let mut visited: BTreeSet<NodeId> = BTreeSet::new();
        let mut queue: VecDeque<(NodeId, usize)> = VecDeque::new();
        visited.insert(start_id.clone());
        queue.push_back((start_id, 0));
        while let Some((current, level)) = queue.pop_front() {
            if level >= depth {
                continue;
            }
            if let Some(neighbors) = adjacency.get(&current) {
                for neighbor in neighbors {
                    if visited.insert(neighbor.clone()) {
                        queue.push_back((neighbor.clone(), level + 1));
                    }
                }
            }
        }
        visited
            .into_iter()
            .filter_map(|id| nodes.get(&id).cloned())
            .collect()
    }

    /// Unresolved references recorded by the resolver.
    pub fn contract_unresolved(&self) -> Vec<Unresolved> {
        self.contract_graph().unresolved
    }

    /// Number of recorded semantic facts.
    pub fn contract_fact_count(&self) -> usize {
        self.contract_facts
            .iter()
            .map(|entry| entry.value().len())
            .sum()
    }
}
