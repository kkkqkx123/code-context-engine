//! Contract graph storage on [`RelationIndex`].
//!
//! Semantic facts are recorded per file while the index is built. The resolved
//! contract graph is rebuilt from all recorded facts, so full builds and hot
//! updates share one code path. Query traversal lives on the persisted snapshot
//! projection (the service layer), not on the in-memory index.

use std::sync::Arc;

use cce_contract::{ContractGraph, SemanticConfig, SemanticFact, resolve};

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
}

#[cfg(test)]
mod tests {
    use super::*;
    use cce_types::{EdgeKind, NodeId, NodeKind};

    const CONTROLLER: &str = r#"
@RestController
@RequestMapping("/order")
public class OrderController {
    @GetMapping("/{id}")
    public OrderRespVO get(Long id) { return null; }
}
class OrderRespVO {
    private Long id;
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

    fn endpoint_count(graph: &ContractGraph) -> usize {
        graph.nodes_of_kind(NodeKind::HTTP_ENDPOINT).count()
    }

    #[test]
    fn rebuilds_contract_graph_from_recorded_facts() {
        let index = index_with_controller();
        let graph = index.contract_graph();
        assert_eq!(endpoint_count(&graph), 1);
        assert!(
            graph
                .edges
                .iter()
                .any(|edge| edge.kind.as_str() == EdgeKind::HTTP_HANDLED_BY)
        );
    }

    #[test]
    fn empty_facts_remove_stale_file_entries() {
        let index = index_with_controller();
        assert!(!index.contract_fact_entries().is_empty());
        index.record_contract_facts("OrderController.java", Vec::new());
        index.rebuild_contract_graph(&SemanticConfig::default());
        assert!(index.contract_fact_entries().is_empty());
        assert_eq!(endpoint_count(&index.contract_graph()), 0);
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
