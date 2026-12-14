//! Subgraph builder.

use super::weights::*;
use std::collections::HashSet;

use sha2::{Digest, Sha256};

use cce_codegraph::index::snapshot_query::{SnapshotEntityQueryOps, SnapshotSymbolQueryOps};
use cce_types::{Entity, EntityId};

use super::super::model::{Confidence, GraphEdge, GraphNode, SubGraph, confidence_of, kind_label};

pub(crate) struct SubGraphBuilder<'a> {
    index: &'a cce_codegraph::index::snapshot_index::LayeredSnapshotIndex,
    nodes: Vec<GraphNode>,
    seen: HashSet<String>,
    edges: Vec<GraphEdge>,
    /// Edge identities already emitted. Both-direction traversals reach the
    /// same edge from each endpoint; without this set every internal edge
    /// would be recorded twice and degree-based metrics would double-count.
    seen_edges: HashSet<String>,
}

impl<'a> SubGraphBuilder<'a> {
    pub(crate) fn new(
        index: &'a cce_codegraph::index::snapshot_index::LayeredSnapshotIndex,
    ) -> Self {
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
        let key = self.index.get_symbol_key_by_entity_id(id);
        let node_id = match &key {
            Some(key) => key.stable_id().0,
            None => self.fallback_id(id),
        };
        if !self.seen.insert(node_id.clone()) {
            return;
        }
        let (label, kind, file, location, scoped_name, signature) = match self.entity_metadata(id) {
            Some(entity) => {
                let file = self.index.get_file_path_by_entity(id).unwrap_or_default();
                (
                    entity.name.clone(),
                    kind_label(&entity.kind),
                    file,
                    location_of(&entity.span),
                    Some(
                        key.as_ref()
                            .map(|key| key.scoped_name.clone())
                            .unwrap_or_else(|| entity.name.clone()),
                    ),
                    (!entity.signature.is_empty()).then_some(entity.signature.clone()),
                )
            }
            None => (
                node_id.clone(),
                "unknown".to_string(),
                String::new(),
                String::new(),
                None,
                None,
            ),
        };
        self.nodes.push(GraphNode {
            id: node_id,
            label,
            kind,
            source_file: file,
            source_location: location,
            scoped_name,
            signature,
        });
    }

    pub(crate) fn insert_call_node(&mut self, node: &cce_codegraph::CallChainNode) -> String {
        let node_id = self.node_id(node.function_id);
        if self.seen.insert(node_id.clone()) {
            let (kind, location, signature) = match self.entity_metadata(node.function_id) {
                Some(entity) => (
                    kind_label(&entity.kind),
                    location_of(&entity.span),
                    (!entity.signature.is_empty()).then_some(entity.signature.clone()),
                ),
                None => ("unknown".to_string(), String::new(), None),
            };
            let location = match node.call_line {
                Some(line) if location.is_empty() => format!("L{line}"),
                _ => location,
            };
            self.nodes.push(GraphNode {
                id: node_id.clone(),
                label: node.function_name.clone(),
                kind,
                source_file: node.file_path.clone(),
                source_location: location,
                scoped_name: Some(node.function_name.clone()),
                signature,
            });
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
        let (target, is_external) = if relation.is_external {
            let id = Self::external_id(relation);
            self.insert_external(&id, &relation.callee_name);
            (id, true)
        } else if let Some(callee) = relation.callee_id {
            self.insert_entity(callee);
            (self.node_id(callee), false)
        } else {
            return;
        };
        let source = self.node_id(caller);
        let relation_str = relation.relation_type.to_string();
        let callsite = relation
            .relation_type
            .is_call()
            .then(|| super::super::model::callsite_of(&relation.span));
        let identity = super::super::model::edge_id_with_callsite(
            &source,
            &target,
            &relation_str,
            callsite.as_deref(),
        );
        // Both-direction traversals reach the same call site from each end;
        // the edge identity, not the emission count, decides what the graph
        // holds. Call-class edges are per call site, non-call edges per
        // entity pair.
        if !self.seen_edges.insert(identity.clone()) {
            return;
        }
        self.edges.push(GraphEdge {
            source,
            target,
            relation: relation_str,
            domain: relation.relation_type.domain().to_string(),
            confidence: confidence_of(relation),
            call_context: Some(relation.call_context.tag().to_string()),
            is_external,
            weight: edge_load(&relation.relation_type, relation.call_frequency),
            cfg_condition: relation.cfg_condition.clone(),
            callsite,
            edge_id: identity,
        });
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
        let confidence = if target.relation_type.is_call()
            && matches!(
                target.call_context,
                cce_types::relation::CallContext::Direct
            ) {
            Confidence::Extracted
        } else {
            Confidence::Inferred
        };
        let relation_type = target.relation_type;
        let call_context = target.call_context.clone();
        let source = self.node_id(source);
        let target = self.node_id(target.function_id);
        let relation_str = relation_type.to_string();
        let identity = super::super::model::edge_id(&source, &target, &relation_str);
        if !self.seen_edges.insert(identity.clone()) {
            return;
        }
        self.edges.push(GraphEdge {
            source,
            target,
            relation: relation_str,
            domain: relation_type.domain().to_string(),
            confidence,
            call_context: Some(call_context.tag().to_string()),
            is_external: false,
            // A path node records the traversal step, not a per-site tally, so
            // the heat factor stays neutral; the bearing is the type's own.
            weight: edge_load(&relation_type, 0),
            cfg_condition: None,
            callsite: None,
            edge_id: identity,
        });
    }

    pub(crate) fn insert_external(&mut self, id: &str, name: &str) {
        if self.seen.insert(id.to_string()) {
            self.nodes.push(GraphNode {
                id: id.to_string(),
                label: name.to_string(),
                kind: "external".to_string(),
                source_file: String::new(),
                source_location: String::new(),
                scoped_name: None,
                signature: None,
            });
        }
    }

    pub(crate) fn node_id(&self, id: EntityId) -> String {
        match self.index.get_symbol_key_by_entity_id(id) {
            Some(key) => key.stable_id().0,
            None => self.fallback_id(id),
        }
    }

    /// Deterministic fallback for entities without a registered symbol key.
    ///
    /// Derived from file, kind, name and byte span instead of the run-local
    /// counter, so identical snapshots always produce the same id. The
    /// `local:` namespace marks it as snapshot-bound: unlike `sym_*` it must
    /// not be used to join entities across runs.
    pub(crate) fn fallback_id(&self, id: EntityId) -> String {
        match self.entity_metadata(id) {
            Some(entity) => {
                let file = self.index.get_file_path_by_entity(id).unwrap_or_default();
                format!(
                    "local:{}:{}:{}:{}-{}",
                    file,
                    kind_label(&entity.kind),
                    entity.name,
                    entity.span.start_byte,
                    entity.span.end_byte,
                )
            }
            None => format!("entity:{}", id.0),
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
        let classification = serde_json::to_string(&relation.external_type)
            .unwrap_or_else(|_| "unknown".to_string());
        let mut hasher = Sha256::new();
        pub(crate) const EXTERNAL_NODE_SCHEMA_VERSION: u64 = 1;
        hasher.update(EXTERNAL_NODE_SCHEMA_VERSION.to_le_bytes());
        for component in [&normalized_name, &owner, &classification] {
            let bytes = component.as_bytes();
            hasher.update((bytes.len() as u64).to_le_bytes());
            hasher.update(bytes);
        }
        format!("xsym_{:x}", hasher.finalize())
    }

    pub(crate) fn entity_metadata(&self, id: EntityId) -> Option<Entity> {
        self.index.get_function_by_entity_id(id)
    }
}
