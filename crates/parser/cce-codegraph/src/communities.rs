//! Deterministic community detection over the relation graph.
//!
//! Weighted label propagation with deterministic tie-breaking, followed by
//! splits for oversized and low-cohesion groups. The input is a node set plus
//! an undirected weighted edge list; the output groups are sorted largest
//! first so community ids stay stable across runs.

use std::collections::{BTreeSet, HashMap};

use cce_types::EntityId;

/// Propagation passes for the Louvain refinement loop.
const MAX_LOUVAIN_PASSES: usize = 10;
/// Resolution: larger values yield more and smaller communities.
/// Communities larger than this fraction of the whole graph are split.
const MAX_COMMUNITY_FRACTION: f64 = 0.25;

/// Minimum size for the oversized split to apply.
const MIN_SPLIT_SIZE: usize = 10;

/// Cohesion below this threshold triggers a second split pass.
const COHESION_SPLIT_THRESHOLD: f64 = 0.05;

/// Minimum size for the cohesion split to apply.
const COHESION_SPLIT_MIN_SIZE: usize = 50;

/// Detect communities over an undirected weighted edge list.
///
/// Nodes without edges become singleton groups. Parallel edges strengthen the
/// pair by summing their weights. Self loops are ignored. The result groups
/// hold members in ascending order and are ordered by decreasing size with a
/// member-lexical tiebreak, so identical groupings always yield identical ids.
pub fn detect_communities(
    nodes: &[EntityId],
    edges: &[(EntityId, EntityId, f32)],
) -> Vec<Vec<EntityId>> {
    let mut sorted_nodes: Vec<EntityId> = nodes.to_vec();
    sorted_nodes.sort();
    sorted_nodes.dedup();
    if sorted_nodes.is_empty() {
        return Vec::new();
    }
    let total = sorted_nodes.len();
    let max_size = MIN_SPLIT_SIZE.max(((total as f64) * MAX_COMMUNITY_FRACTION) as usize);

    let mut groups = partition_labels(&sorted_nodes, edges);

    let mut split_once: Vec<Vec<EntityId>> = Vec::with_capacity(groups.len());
    for group in groups.drain(..) {
        if group.len() > max_size {
            let sub = split_group(&group, edges);
            if sub.len() > 1 {
                split_once.extend(sub);
            } else {
                split_once.push(group);
            }
        } else {
            split_once.push(group);
        }
    }

    let mut final_groups: Vec<Vec<EntityId>> = Vec::with_capacity(split_once.len());
    for group in split_once.drain(..) {
        if group.len() >= COHESION_SPLIT_MIN_SIZE
            && cohesion_score(&group, edges) < COHESION_SPLIT_THRESHOLD
        {
            let sub = split_group(&group, edges);
            if sub.len() > 1 {
                final_groups.extend(sub);
            } else {
                final_groups.push(group);
            }
        } else {
            final_groups.push(group);
        }
    }

    sort_groups(final_groups)
}

/// Cohesion of one group: intra-group pairs joined by at least one edge over
/// all possible pairs. Singletons are fully cohesive by definition.
pub fn cohesion_score(members: &[EntityId], edges: &[(EntityId, EntityId, f32)]) -> f64 {
    let n = members.len();
    if n <= 1 {
        return 1.0;
    }
    let member_set: BTreeSet<u64> = members.iter().map(|id| id.0).collect();
    let mut pairs: BTreeSet<(u64, u64)> = BTreeSet::new();
    for (from, to, weight) in edges {
        if !is_usable_weight(*weight) || from == to {
            continue;
        }
        if member_set.contains(&from.0) && member_set.contains(&to.0) {
            let (low, high) = if from.0 <= to.0 {
                (from.0, to.0)
            } else {
                (to.0, from.0)
            };
            pairs.insert((low, high));
        }
    }
    let possible = (n * (n - 1) / 2) as f64;
    if possible <= 0.0 {
        return 1.0;
    }
    (pairs.len() as f64 / possible).min(1.0)
}

fn is_usable_weight(weight: f32) -> bool {
    weight.is_finite() && weight > 0.0
}

fn partition_labels(nodes: &[EntityId], edges: &[(EntityId, EntityId, f32)]) -> Vec<Vec<EntityId>> {
    let count = nodes.len();
    let mut position: HashMap<EntityId, usize> = HashMap::with_capacity(count);
    for (index, node) in nodes.iter().enumerate() {
        position.insert(*node, index);
    }
    let mut adjacency: Vec<Vec<(usize, f64)>> = vec![Vec::new(); count];
    for (from, to, weight) in edges {
        if !is_usable_weight(*weight) || from == to {
            continue;
        }
        let (Some(from_index), Some(to_index)) = (position.get(from), position.get(to)) else {
            continue;
        };
        let w = *weight as f64;
        adjacency[*from_index].push((*to_index, w));
        adjacency[*to_index].push((*from_index, w));
    }
    let mut degrees = vec![0.0f64; count];
    for (index, neighbours) in adjacency.iter().enumerate() {
        degrees[index] = neighbours.iter().map(|(_, w)| *w).sum();
    }
    let total: f64 = degrees.iter().sum();
    let m = total / 2.0;
    if m <= 0.0 {
        return nodes.iter().map(|node| vec![*node]).collect();
    }
    let gamma = 0.5f64;
    let mut node_com: Vec<usize> = (0..count).collect();
    let mut stot: Vec<f64> = degrees.clone();
    for _ in 0..MAX_LOUVAIN_PASSES {
        let mut moved = 0usize;
        for node in 0..count {
            if adjacency[node].is_empty() {
                continue;
            }
            let current = node_com[node];
            let degree = degrees[node];
            stot[current] -= degree;
            let mut acc: HashMap<usize, f64> = HashMap::new();
            for (neighbour, weight) in &adjacency[node] {
                *acc.entry(node_com[*neighbour]).or_insert(0.0) += *weight;
            }
            let own_weight = acc.get(&current).copied().unwrap_or(0.0);
            let remove_cost = own_weight * m - gamma * stot[current] * degree;
            let mut candidates: Vec<usize> = acc.keys().copied().collect();
            candidates.sort_unstable();
            let mut best_com = current;
            let mut best_gain = remove_cost;
            for candidate in candidates {
                let gain = acc[&candidate] * m - gamma * stot[candidate] * degree;
                if gain > best_gain {
                    best_gain = gain;
                    best_com = candidate;
                }
            }
            stot[best_com] += degree;
            if best_com != current {
                node_com[node] = best_com;
                moved += 1;
            }
        }
        if moved == 0 {
            break;
        }
    }

    let mut grouped: HashMap<usize, Vec<EntityId>> = HashMap::new();
    for (index, node) in nodes.iter().enumerate() {
        grouped.entry(node_com[index]).or_default().push(*node);
    }
    let mut groups: Vec<Vec<EntityId>> = grouped.into_values().collect();
    for group in &mut groups {
        group.sort();
    }
    groups
}

fn split_group(group: &[EntityId], edges: &[(EntityId, EntityId, f32)]) -> Vec<Vec<EntityId>> {
    if group.len() < 2 {
        return vec![group.to_vec()];
    }
    let member_set: BTreeSet<u64> = group.iter().map(|id| id.0).collect();
    let mut has_edge = false;
    for (from, to, weight) in edges {
        if !is_usable_weight(*weight) || from == to {
            continue;
        }
        if member_set.contains(&from.0) && member_set.contains(&to.0) {
            has_edge = true;
            break;
        }
    }
    if !has_edge {
        return group.iter().map(|id| vec![*id]).collect();
    }
    let mut sorted: Vec<EntityId> = group.to_vec();
    sorted.sort();
    let induced: Vec<(EntityId, EntityId, f32)> = edges
        .iter()
        .filter_map(|(from, to, weight)| {
            if is_usable_weight(*weight)
                && from != to
                && member_set.contains(&from.0)
                && member_set.contains(&to.0)
            {
                Some((*from, *to, *weight))
            } else {
                None
            }
        })
        .collect();
    let sub = partition_labels(&sorted, &induced);
    if sub.len() <= 1 { vec![sorted] } else { sub }
}

fn sort_groups(mut groups: Vec<Vec<EntityId>>) -> Vec<Vec<EntityId>> {
    for group in &mut groups {
        group.sort();
    }
    groups.sort_by(|left, right| right.len().cmp(&left.len()).then_with(|| left.cmp(right)));
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edges_of(pairs: &[(u64, u64)]) -> Vec<(EntityId, EntityId, f32)> {
        pairs
            .iter()
            .map(|(from, to)| (EntityId(*from), EntityId(*to), 1.0))
            .collect()
    }

    fn nodes_of(ids: &[u64]) -> Vec<EntityId> {
        let mut nodes: Vec<EntityId> = ids.iter().map(|id| EntityId(*id)).collect();
        nodes.sort();
        nodes
    }

    #[test]
    fn empty_input_yields_no_groups() {
        let groups = detect_communities(&[], &[]);
        assert!(groups.is_empty());
    }

    #[test]
    fn isolates_become_singletons() {
        let nodes = nodes_of(&[1, 2, 3]);
        let groups = detect_communities(&nodes, &[]);
        assert_eq!(groups.len(), 3);
        for group in &groups {
            assert_eq!(group.len(), 1);
        }
    }

    #[test]
    fn two_cliques_separate() {
        let nodes = nodes_of(&[1, 2, 3, 4, 5, 6]);
        let edges = edges_of(&[(1, 2), (2, 3), (1, 3), (4, 5), (5, 6), (4, 6), (3, 4)]);
        let groups = detect_communities(&nodes, &edges);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].len(), 3);
        assert_eq!(groups[1].len(), 3);
    }

    #[test]
    fn detection_is_deterministic() {
        let nodes = nodes_of(&[1, 2, 3, 4, 5, 6]);
        let edges = edges_of(&[(1, 2), (2, 3), (4, 5), (5, 6), (3, 4)]);
        let first = detect_communities(&nodes, &edges);
        let second = detect_communities(&nodes, &edges);
        assert_eq!(first, second);
    }

    #[test]
    fn invalid_weights_are_ignored() {
        let nodes = nodes_of(&[1, 2]);
        let edges = vec![
            (EntityId(1), EntityId(2), f32::NAN),
            (EntityId(1), EntityId(2), -1.0),
        ];
        let groups = detect_communities(&nodes, &edges);
        assert_eq!(groups.len(), 2);
    }

    #[test]
    fn cohesion_of_triangle_is_one() {
        let members = nodes_of(&[1, 2, 3]);
        let edges = edges_of(&[(1, 2), (2, 3), (1, 3)]);
        assert!((cohesion_score(&members, &edges) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn cohesion_of_chain_is_partial() {
        let members = nodes_of(&[1, 2, 3]);
        let edges = edges_of(&[(1, 2), (2, 3)]);
        let score = cohesion_score(&members, &edges);
        assert!((score - (2.0 / 3.0)).abs() < 1e-9);
    }
}
