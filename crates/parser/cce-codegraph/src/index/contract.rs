//! Contract graph storage and queries on [`RelationIndex`].
//!
//! Semantic facts are recorded per file while the index is built. The resolved
//! contract graph is rebuilt from all recorded facts, so full builds and hot
//! updates share one code path.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use cce_contract::{ContractGraph, SemanticConfig, SemanticFact, Unresolved, resolve};
use cce_types::{GraphEdge, GraphNode, NodeId};

use crate::index::RelationIndex;

impl RelationIndex {
    /// Replace the semantic facts recorded for one file.
    ///
    /// Empty facts remove the entry so deleted files never keep stale facts.
    pub fn record_contract_facts(&self, file: &str, facts: Vec<SemanticFact>) {
        if facts.is_empty() {
            self.contract_facts.remove(file);
        } else {
            self.contract_facts.insert(file.to_string(), facts);
        }
    }

    /// Rebuild the contract graph from all recorded facts.
    ///
    /// Files are visited in sorted order so the resulting graph is deterministic
    /// regardless of hot-update order or `DashMap` iteration order.
    pub fn rebuild_contract_graph(&self, config: &SemanticConfig) {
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
        let graph = resolve(&facts, config);
        *self.contract_graph.write() = Arc::new(graph);
    }

    /// Snapshot of the resolved contract graph.
    ///
    /// Reads share the published graph: no per-query deep copy is made.
    pub fn contract_graph(&self) -> Arc<ContractGraph> {
        Arc::clone(&self.contract_graph.read())
    }

    /// Recorded per-file facts, ordered by file path.
    ///
    /// Hot updates re-extract only the affected files; the caller merges these
    /// entries into the base generation's facts before resolving.
    pub fn contract_fact_entries(&self) -> Vec<(String, Vec<SemanticFact>)> {
        let mut files: Vec<String> = self
            .contract_facts
            .iter()
            .map(|entry| entry.key().clone())
            .collect();
        files.sort();
        files
            .into_iter()
            .filter_map(|file| {
                self.contract_facts
                    .get(&file)
                    .map(|entry| (file.clone(), entry.value().clone()))
            })
            .collect()
    }

    /// Nodes filtered by kind, sorted by id.
    pub fn contract_nodes_by_kind(&self, kind: &str) -> Vec<GraphNode> {
        let graph = self.contract_graph();
        graph.nodes_of_kind(kind).cloned().collect()
    }

    /// Outgoing edges of a node, sorted by kind and target.
    pub fn contract_edges_from(&self, node: &str) -> Vec<GraphEdge> {
        let graph = self.contract_graph();
        graph
            .edges_from(&NodeId(node.to_string()))
            .cloned()
            .collect()
    }

    /// Forward reachability from a node, including the start node.
    ///
    /// Breadth-first and deterministic; used by impact queries before any
    /// ranking or filtering is applied. Only the visited nodes are cloned.
    pub fn contract_impact(&self, start: &str, depth: usize) -> Vec<GraphNode> {
        let graph = self.contract_graph();
        let start_id = NodeId(start.to_string());
        if graph.node(&start_id).is_none() {
            return Vec::new();
        }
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
        visited.insert(start_id.clone());
        queue.push_back((start_id, 0));
        while let Some((current, level)) = queue.pop_front() {
            if level >= depth {
                continue;
            }
            if let Some(neighbors) = adjacency.get(&current) {
                for neighbor in neighbors {
                    if visited.insert((*neighbor).clone()) {
                        queue.push_back(((*neighbor).clone(), level + 1));
                    }
                }
            }
        }
        visited
            .iter()
            .filter_map(|id| graph.node(id).cloned())
            .collect()
    }

    /// Unresolved references recorded by the resolver.
    pub fn contract_unresolved(&self) -> Vec<Unresolved> {
        self.contract_graph().unresolved.clone()
    }

    /// Number of recorded semantic facts.
    pub fn contract_fact_count(&self) -> usize {
        self.contract_facts
            .iter()
            .map(|entry| entry.value().len())
            .sum()
    }

    /// Whether the graph carries any contract node of the given kind.
    pub fn contract_has_kind(&self, kind: &str) -> bool {
        self.contract_graph().nodes_of_kind(kind).next().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cce_types::NodeKind;

    const CONTROLLER: &str = r#"
@RestController
@RequestMapping("/order")
public class OrderController {
    @GetMapping("/{id}")
    public OrderRespVO get(Long id) { return null; }
}
"#;

    fn index_with_controller() -> RelationIndex {
        let index = RelationIndex::new();
        index.record_contract_facts(
            "OrderController.java",
            cce_contract::extract_file(
                "OrderController.java",
                "java",
                CONTROLLER,
                &SemanticConfig::default(),
            ),
        );
        index.rebuild_contract_graph(&SemanticConfig::default());
        index
    }

    #[test]
    fn rebuilds_contract_graph_from_recorded_facts() {
        let index = index_with_controller();
        assert!(index.contract_has_kind(NodeKind::HTTP_ENDPOINT));
        assert!(index.contract_has_kind(NodeKind::DTO));
        assert_eq!(
            index.contract_nodes_by_kind(NodeKind::HTTP_ENDPOINT).len(),
            1
        );
        let edges = index.contract_edges_from("http:GET:/order/{id}");
        assert!(
            edges
                .iter()
                .any(|edge| edge.kind.as_str() == cce_types::EdgeKind::HTTP_HANDLED_BY)
        );
    }

    #[test]
    fn impact_walk_is_bounded_and_includes_the_start_node() {
        let index = index_with_controller();
        let one_hop = index.contract_impact("http:GET:/order/{id}", 1);
        assert_eq!(one_hop.len(), 2);
        assert!(
            one_hop
                .iter()
                .any(|node| node.id.as_str() == "http:GET:/order/{id}")
        );
        let zero_hop = index.contract_impact("http:GET:/order/{id}", 0);
        assert_eq!(zero_hop.len(), 1);
        assert!(index.contract_impact("table:missing", 3).is_empty());
    }

    #[test]
    fn empty_facts_remove_stale_file_entries() {
        let index = index_with_controller();
        assert_eq!(index.contract_fact_count(), 3);
        index.record_contract_facts("OrderController.java", Vec::new());
        index.rebuild_contract_graph(&SemanticConfig::default());
        assert_eq!(index.contract_fact_count(), 0);
        assert!(!index.contract_has_kind(NodeKind::HTTP_ENDPOINT));
    }

    #[test]
    fn published_snapshots_are_isolated_from_later_rebuilds() {
        let index = index_with_controller();
        let before = index.contract_graph();
        index.record_contract_facts("OrderController.java", Vec::new());
        index.rebuild_contract_graph(&SemanticConfig::default());
        let after = index.contract_graph();
        assert!(before.node(&NodeId::http("get", "/order/{id}")).is_some());
        assert!(after.node(&NodeId::http("get", "/order/{id}")).is_none());
    }
}
