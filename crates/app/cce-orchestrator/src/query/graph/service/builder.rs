//! Subgraph builder.

use std::collections::HashSet;

use sha2::{Digest, Sha256};

use cce_codegraph::index::snapshot_index::LayeredSnapshotIndex;
use cce_codegraph::index::snapshot_query::{SnapshotEntityQueryOps, SnapshotSymbolQueryOps};
use cce_types::{
    Entity, EntityId, GraphEdge, GraphNode, NodeId, NodeKind, Span, SubGraph, kind_label,
};

pub(crate) struct SubGraphBuilder<'a> {
    index: &'a LayeredSnapshotIndex,
    nodes: Vec<GraphNode>,
    seen: HashSet<String>,
    edges: Vec<GraphEdge>,
    /// Edge identities already emitted. Both-direction traversals reach the
    /// same edge from each endpoint; without this set every internal edge
    /// would be recorded twice and degree-based metrics would double-count.
    seen_edges: HashSet<String>,
}

impl<'a> SubGraphBuilder<'a> {
    pub(crate) fn new(index: &'a LayeredSnapshotIndex) -> Self {
        Self {
            index,
            nodes: Vec::new(),
            seen: HashSet::new(),
            edges: Vec::new(),
            seen_edges: HashSet::new(),
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.nodes.len()
    }

    pub(crate) fn finish(self) -> SubGraph {
        SubGraph {
            nodes: self.nodes,
            edges: self.edges,
        }
    }

    pub(crate) fn insert_entity(&mut self, id: EntityId) {
        let node_id = self.node_id(id);
        if !self.seen.insert(node_id.clone()) {
            return;
        }
        let node = match self.entity_metadata(id) {
            Some(entity) => {
                let file = self.index.get_file_path_by_entity(id).unwrap_or_default();
                let mut node = GraphNode::new(
                    NodeId(node_id.clone()),
                    NodeKind(NodeKind::SYMBOL.to_string()),
                    entity.name.clone(),
                )
                .with_file(file)
                .with_span(entity.span)
                .with_subtype(kind_label(&entity.kind))
                .with_scoped_name(
                    self.index
                        .get_symbol_key_by_entity_id(id)
                        .map(|key| key.scoped_name.clone())
                        .unwrap_or_else(|| entity.name.clone()),
                );
                if !entity.signature.is_empty() {
                    node = node.with_signature(entity.signature.clone());
                }
                node
            }
            None => GraphNode::new(
                NodeId(node_id.clone()),
                NodeKind("unknown".to_string()),
                node_id.clone(),
            ),
        };
        self.nodes.push(node);
    }

    pub(crate) fn insert_call_node(&mut self, node: &cce_codegraph::CallChainNode) -> String {
        let node_id = self.node_id(node.function_id);
        if self.seen.insert(node_id.clone()) {
            let entity = self.entity_metadata(node.function_id);
            let mut graph_node = GraphNode::new(
                NodeId(node_id.clone()),
                NodeKind(NodeKind::SYMBOL.to_string()),
                node.function_name.clone(),
            )
            .with_file(node.file_path.clone())
            .with_scoped_name(node.function_name.clone());
            if let Some(entity) = &entity {
                graph_node = graph_node
                    .with_span(entity.span)
                    .with_subtype(kind_label(&entity.kind));
                if !entity.signature.is_empty() {
                    graph_node = graph_node.with_signature(entity.signature.clone());
                }
            } else if let Some(line) = node.call_line {
                let row = line.saturating_sub(1);
                graph_node = graph_node.with_span(Span::new(0, 0, row, 0, row, 0));
            }
            self.nodes.push(graph_node);
        }
        node_id
    }

    pub(crate) fn insert_relation(
        &mut self,
        caller: EntityId,
        relation: &cce_types::ResolvedRelation,
    ) {
        // External and internal links differ only in the target node: the
        // classification, confidence and bearing all derive from the same
        // parsed relation type, so they must not diverge by endpoint.
        let target = if relation.is_external {
            let id = external_id(relation);
            self.insert_external(&id, &relation.callee_name);
            id
        } else if let Some(callee) = relation.callee_id {
            self.insert_entity(callee);
            self.node_id(callee)
        } else {
            return;
        };
        let source = self.node_id(caller);
        let file = self
            .index
            .get_file_path_by_entity(caller)
            .unwrap_or_default();
        let edge = match GraphEdge::from_relation(NodeId(source), NodeId(target), relation, &file) {
            Ok(edge) => edge,
            Err(_) => return,
        };
        // Both-direction traversals reach the same call site from each end;
        // the edge identity, not the emission count, decides what the graph
        // holds. Call-class edges are per call site, non-call edges per
        // entity pair.
        if !self.seen_edges.insert(edge.edge_id.clone()) {
            return;
        }
        self.edges.push(edge);
    }

    pub(crate) fn insert_edge(&mut self, edge: (EntityId, cce_types::ResolvedRelation)) {
        let (caller, relation) = edge;
        self.insert_relation(caller, &relation);
    }

    pub(crate) fn insert_path_edge(
        &mut self,
        source: EntityId,
        target: &cce_codegraph::CallChainNode,
    ) {
        let source = self.node_id(source);
        let target_id = self.node_id(target.function_id);
        let edge = match GraphEdge::from_step(
            NodeId(source),
            NodeId(target_id),
            target.relation_type,
            &target.call_context,
        ) {
            Ok(edge) => edge,
            Err(_) => return,
        };
        if !self.seen_edges.insert(edge.edge_id.clone()) {
            return;
        }
        self.edges.push(edge);
    }

    pub(crate) fn insert_external(&mut self, id: &str, name: &str) {
        if self.seen.insert(id.to_string()) {
            self.nodes.push(GraphNode::new(
                NodeId(id.to_string()),
                NodeKind(NodeKind::EXTERNAL.to_string()),
                name.to_string(),
            ));
        }
    }

    pub(crate) fn node_id(&self, id: EntityId) -> String {
        node_id_of(self.index, id)
    }

    pub(crate) fn entity_metadata(&self, id: EntityId) -> Option<Entity> {
        self.index.get_function_by_entity_id(id)
    }
}

/// Stable node id of one entity in the index.
///
/// Registered symbols use their content digest (`sym_<sha256>`). Entities
/// without a registered symbol key fall back to a deterministic snapshot-
/// bound id derived from file, kind, name and byte span instead of the
/// run-local counter, so identical snapshots always produce the same id.
/// Unlike `sym_*`, the `local:` namespace must not be used to join entities
/// across runs.
pub(crate) fn node_id_of(index: &LayeredSnapshotIndex, id: EntityId) -> String {
    match index.get_symbol_key_by_entity_id(id) {
        Some(key) => key.stable_id().0,
        None => match index.get_function_by_entity_id(id) {
            Some(entity) => format!(
                "local:{}:{}:{}:{}-{}",
                index.get_file_path_by_entity(id).unwrap_or_default(),
                kind_label(&entity.kind),
                entity.name,
                entity.span.start_byte,
                entity.span.end_byte,
            ),
            None => format!("entity:{}", id.0),
        },
    }
}

/// Content-addressed external node id.
///
/// The receiver call text is display data, not identity. The id hashes the
/// normalized call text together with the resolved receiver type when
/// known and the external classification, so same-named variables of
/// different types stay apart and identical targets hash identically. The
/// `xsym_` namespace uses the same digest shape as
/// `StableSymbolKey::stable_id`, which bounds both length and charset
/// regardless of the source text.
pub(crate) fn external_id(relation: &cce_types::ResolvedRelation) -> String {
    let normalized_name: String = relation
        .callee_name
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let owner: String = relation
        .owner_type
        .as_deref()
        .unwrap_or("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let classification =
        serde_json::to_string(&relation.external_type).unwrap_or_else(|_| "unknown".to_string());
    let mut hasher = Sha256::new();
    const EXTERNAL_NODE_SCHEMA_VERSION: u64 = 1;
    hasher.update(EXTERNAL_NODE_SCHEMA_VERSION.to_le_bytes());
    for component in [&normalized_name, &owner, &classification] {
        let bytes = component.as_bytes();
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    }
    format!("xsym_{:x}", hasher.finalize())
}
