//! Graph centrality metrics over the relation index.
//!
//! Provides degree centrality and PageRank over the resolved relation
//! edges. All metrics operate on a snapshot index and return deterministic
//! results ordered by entity id.

use std::collections::HashMap;

use cce_types::EntityId;

use crate::index::snapshot_index::LayeredSnapshotIndex;
use crate::index::view::RelationIndexView;

/// PageRank damping factor.
const PAGERANK_DAMPING: f64 = 0.85;

/// PageRank convergence threshold.
const PAGERANK_EPSILON: f64 = 1e-6;

/// Maximum PageRank iterations.
const PAGERANK_MAX_ITER: usize = 100;

/// Graph metrics for a single entity.
#[derive(Debug, Clone, Default)]
pub struct EntityMetrics {
    /// Normalized degree centrality (0.0 to 1.0).
    pub degree_centrality: f64,
    /// PageRank score.
    pub pagerank: f64,
}

/// Caller-keyed out-edges, kept separate from the undirected adjacency
/// because PageRank flows along the direction of the call, not across it.
fn build_out_edges(
    index: &LayeredSnapshotIndex,
    nodes: &[EntityId],
) -> HashMap<EntityId, Vec<EntityId>> {
    let mut out: HashMap<EntityId, Vec<EntityId>> = HashMap::new();
    for node in nodes {
        out.insert(*node, Vec::new());
    }
    index.for_each_resolved_relation(|caller, relations| {
        let callees: Vec<EntityId> = relations
            .iter()
            .filter_map(|relation| relation.callee_id)
            .filter(|callee| *callee != caller && out.contains_key(callee))
            .collect();
        if let Some(out_edges) = out.get_mut(&caller) {
            out_edges.extend(callees);
        }
    });
    out
}

/// Compute graph metrics for all entities in the index.
pub fn compute_metrics(index: &LayeredSnapshotIndex) -> HashMap<EntityId, EntityMetrics> {
    let nodes: Vec<EntityId> = {
        let mut ids: Vec<EntityId> = Vec::new();
        index.for_each_function(|id, _| ids.push(id));
        ids.sort();
        ids
    };

    let n = nodes.len();
    if n == 0 {
        return HashMap::new();
    }

    let adjacency = build_adjacency(index, &nodes);
    let out_edges = build_out_edges(index, &nodes);
    let degree = compute_degree_centrality(&nodes, &adjacency);
    let pagerank = compute_pagerank(&nodes, &out_edges);

    let mut result = HashMap::new();
    for node in &nodes {
        result.insert(
            *node,
            EntityMetrics {
                degree_centrality: degree[node],
                pagerank: pagerank[node],
            },
        );
    }
    result
}

/// Undirected adjacency over the resolved call edges.
///
/// Every edge contributes to both endpoints. Degree centrality is defined
/// on the undirected projection of the call graph: a call from `a` to `b`
/// raises the degree of `a` and of `b` alike. PageRank consumes the same
/// list and is the one metric that must stay directed, so it re-reads the
/// caller-keyed edges itself.
fn build_adjacency(
    index: &LayeredSnapshotIndex,
    nodes: &[EntityId],
) -> HashMap<EntityId, Vec<EntityId>> {
    let mut adj: HashMap<EntityId, Vec<EntityId>> = HashMap::new();
    for node in nodes {
        adj.insert(*node, Vec::new());
    }
    index.for_each_resolved_relation(|caller, relations| {
        if !adj.contains_key(&caller) {
            return;
        }
        for callee in relations.iter().filter_map(|relation| relation.callee_id) {
            if callee == caller || !adj.contains_key(&callee) {
                continue;
            }
            adj.get_mut(&caller)
                .expect("caller is in scope")
                .push(callee);
            adj.get_mut(&callee)
                .expect("callee is in scope")
                .push(caller);
        }
    });
    adj
}

fn compute_degree_centrality(
    nodes: &[EntityId],
    adjacency: &HashMap<EntityId, Vec<EntityId>>,
) -> HashMap<EntityId, f64> {
    let n = nodes.len();
    let mut result = HashMap::new();
    if n <= 1 {
        for node in nodes {
            result.insert(*node, 0.0);
        }
        return result;
    }
    let max_degree = (n - 1) as f64;
    for node in nodes {
        let degree = adjacency.get(node).map(|v| v.len()).unwrap_or(0) as f64;
        result.insert(*node, degree / max_degree);
    }
    result
}

fn compute_pagerank(
    nodes: &[EntityId],
    adjacency: &HashMap<EntityId, Vec<EntityId>>,
) -> HashMap<EntityId, f64> {
    let n = nodes.len();
    let mut pr: HashMap<EntityId, f64> = HashMap::new();
    let initial = 1.0 / n as f64;
    for node in nodes {
        pr.insert(*node, initial);
    }

    let mut out_degree: HashMap<EntityId, usize> = HashMap::new();
    for node in nodes {
        out_degree.insert(*node, adjacency.get(node).map(|v| v.len()).unwrap_or(0));
    }

    for _ in 0..PAGERANK_MAX_ITER {
        let mut new_pr: HashMap<EntityId, f64> = HashMap::new();
        let mut dangling_sum = 0.0;
        for node in nodes {
            if out_degree[node] == 0 {
                dangling_sum += pr[node];
            }
        }
        let dangling_contrib = dangling_sum / n as f64;

        for node in nodes {
            let mut rank =
                (1.0 - PAGERANK_DAMPING) / n as f64 + PAGERANK_DAMPING * dangling_contrib;
            for other in nodes {
                if let Some(neighbors) = adjacency.get(other)
                    && neighbors.contains(node)
                {
                    let out = out_degree[other] as f64;
                    if out > 0.0 {
                        rank += PAGERANK_DAMPING * (pr[other] / out);
                    }
                }
            }
            new_pr.insert(*node, rank);
        }

        let mut max_diff = 0.0;
        for node in nodes {
            let diff = (new_pr[node] - pr[node]).abs();
            if diff > max_diff {
                max_diff = diff;
            }
        }
        pr = new_pr;
        if max_diff < PAGERANK_EPSILON {
            break;
        }
    }
    pr
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::EntityIndexOps;
    use crate::index::core::RelationIndex;
    use cce_types::{Entity, EntityKind, RelationType, ResolvedRelation, Span};
    use std::collections::HashMap;
    use std::sync::Arc;

    fn test_entity(id: u64, name: &str) -> Entity {
        Entity {
            id: EntityId(id),
            kind: EntityKind::Function,
            name: name.to_string(),
            signature: String::new(),
            parameters: Vec::new(),
            return_type: None,
            span: Span::default(),
            depth: 0,
            parent: None,
            children: Vec::new(),
            doc_comment: None,
            modifiers: Vec::new(),
            attributes: HashMap::new(),
            metadata: HashMap::new(),
            is_stdlib: false,
            subtype: None,
            stdlib_category: None,
        }
    }

    fn relation(from: u64, to: u64) -> ResolvedRelation {
        ResolvedRelation {
            caller: EntityId(from),
            callee_id: Some(EntityId(to)),
            callee_name: format!("fn{to}"),
            relation_type: RelationType::DirectCall,
            span: Span::default(),
            is_external: false,
            external_type: None,
            callee_symbol: None,
            stdlib_category: None,
            owner_type: None,
            call_context: cce_types::relation::CallContext::Direct,
            overload_signature: None,
            call_frequency: 1,
            cfg_condition: None,
        }
    }

    #[test]
    fn empty_graph_has_no_metrics() {
        let index = RelationIndex::new();
        let snapshot = LayeredSnapshotIndex::new(Arc::new(
            crate::index::snapshot_index::RelationSnapshotIndex::from_index_owned(
                &mut index.clone(),
            ),
        ));
        let metrics = compute_metrics(&snapshot);
        assert!(metrics.is_empty());
    }

    #[test]
    fn single_node_has_zero_metrics() {
        let mut index = RelationIndex::new();
        index.add_function_with_path(EntityId(1), test_entity(1, "a"), "a.rs".into());
        let snapshot = LayeredSnapshotIndex::new(Arc::new(
            crate::index::snapshot_index::RelationSnapshotIndex::from_index_owned(&mut index),
        ));
        let metrics = compute_metrics(&snapshot);
        assert_eq!(metrics.len(), 1);
        let m = &metrics[&EntityId(1)];
        assert_eq!(m.degree_centrality, 0.0);
        assert!((m.pagerank - 1.0).abs() < 1e-6);
    }

    #[test]
    fn chain_graph_degree_centrality() {
        let mut index = RelationIndex::new();
        for id in 1u64..=3 {
            index.add_function_with_path(
                EntityId(id),
                test_entity(id, &format!("fn{id}")),
                "lib.rs".into(),
            );
        }
        index.add_resolved_relation(relation(1, 2));
        index.add_resolved_relation(relation(2, 3));
        let snapshot = LayeredSnapshotIndex::new(Arc::new(
            crate::index::snapshot_index::RelationSnapshotIndex::from_index_owned(&mut index),
        ));
        let metrics = compute_metrics(&snapshot);
        assert_eq!(metrics[&EntityId(1)].degree_centrality, 0.5);
        assert_eq!(metrics[&EntityId(2)].degree_centrality, 1.0);
        assert_eq!(metrics[&EntityId(3)].degree_centrality, 0.5);
    }

    #[test]
    fn pagerank_sums_to_one() {
        let mut index = RelationIndex::new();
        for id in 1u64..=4 {
            index.add_function_with_path(
                EntityId(id),
                test_entity(id, &format!("fn{id}")),
                "lib.rs".into(),
            );
        }
        index.add_resolved_relation(relation(1, 2));
        index.add_resolved_relation(relation(2, 3));
        index.add_resolved_relation(relation(3, 4));
        index.add_resolved_relation(relation(4, 1));
        let snapshot = LayeredSnapshotIndex::new(Arc::new(
            crate::index::snapshot_index::RelationSnapshotIndex::from_index_owned(&mut index),
        ));
        let metrics = compute_metrics(&snapshot);
        let sum: f64 = metrics.values().map(|m| m.pagerank).sum();
        assert!((sum - 1.0).abs() < 1e-6);
    }
}
