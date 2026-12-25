//! Community detection.

use super::style::*;
use super::topology::*;
use super::*;
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use compograph_graph::Positions;
use compograph_render::{Camera, graph_bounds, world_viewport_rect};
use compograph_types::{Point2, Vec2};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommunityInfo {
    pub id: usize,
    pub hub: usize,
    pub size: usize,
}

impl Topology {
    /// Content hash of the answer, keying the cached partition.
    ///
    /// The same answer reached through another tab reuses the cached
    /// communities instead of re-running the propagation.
    pub fn fingerprint(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.nodes.len().hash(&mut hasher);
        for node in &self.nodes {
            node.id.hash(&mut hasher);
            node.label.hash(&mut hasher);
            node.kind.hash(&mut hasher);
        }
        self.edges.len().hash(&mut hasher);
        for edge in &self.edges {
            edge.source.hash(&mut hasher);
            edge.target.hash(&mut hasher);
            edge.relation.hash(&mut hasher);
            edge.domain.hash(&mut hasher);
            edge.confidence.hash(&mut hasher);
            edge.weight.to_bits().hash(&mut hasher);
            edge.cfg_condition.hash(&mut hasher);
        }
        hasher.finish()
    }

    /// Community id per node from deterministic label propagation.
    ///
    /// Nodes start from their own index and iteratively adopt the
    /// strongest-weighted neighbour community; ties break towards the
    /// smallest community id and nodes are visited in index order, so the
    /// result is fully deterministic. Edge weights multiply the stored
    /// weight by the confidence discount, and the graph is treated as
    /// undirected. Oversized groups are split once on their induced subgraph.
    /// Ids are compacted largest-group-first with a member-lexical tiebreak,
    /// matching the backend partition ordering.
    pub fn communities(&self) -> Vec<usize> {
        let count = self.nodes.len();
        if count == 0 {
            return Vec::new();
        }
        let mut adjacency: Vec<Vec<(usize, f32)>> = vec![Vec::new(); count];
        for edge in &self.edges {
            if edge.source >= count || edge.target >= count {
                continue;
            }
            let weight = edge.weight.max(0.0) * confidence_discount(&edge.confidence);
            if weight <= 0.0 || !weight.is_finite() {
                continue;
            }
            if edge.source == edge.target {
                continue;
            }
            adjacency[edge.source].push((edge.target, weight));
            adjacency[edge.target].push((edge.source, weight));
        }
        let labels = Self::propagate(&adjacency);
        let mut grouped: HashMap<usize, Vec<usize>> = HashMap::new();
        for (node, label) in labels.into_iter().enumerate() {
            grouped.entry(label).or_default().push(node);
        }
        let max_size = 10usize.max(((count as f64) * 0.25) as usize);
        let mut groups: Vec<Vec<usize>> = Vec::with_capacity(grouped.len());
        for (_, members) in grouped {
            if members.len() > max_size {
                let split = Self::split_members(&members, &adjacency);
                if split.len() > 1 {
                    groups.extend(split);
                    continue;
                }
            }
            groups.push(members);
        }
        for group in &mut groups {
            group.sort_unstable();
        }
        groups.sort_by(|left, right| {
            right.len().cmp(&left.len()).then_with(|| {
                let left_key: Vec<&str> = left
                    .iter()
                    .map(|node| self.nodes[*node].id.as_str())
                    .collect();
                let right_key: Vec<&str> = right
                    .iter()
                    .map(|node| self.nodes[*node].id.as_str())
                    .collect();
                left_key.cmp(&right_key)
            })
        });
        let mut assignment = vec![0usize; count];
        for (id, members) in groups.iter().enumerate() {
            for node in members {
                assignment[*node] = id;
            }
        }
        assignment
    }

    pub(crate) fn propagate(adjacency: &[Vec<(usize, f32)>]) -> Vec<usize> {
        let count = adjacency.len();
        let mut labels: Vec<usize> = (0..count).collect();
        for _ in 0..20 {
            let mut changed = false;
            for node in 0..count {
                if adjacency[node].is_empty() {
                    continue;
                }
                let mut masses: HashMap<usize, f32> = HashMap::new();
                for (neighbour, weight) in &adjacency[node] {
                    *masses.entry(labels[*neighbour]).or_insert(0.0) += *weight;
                }
                let mut best_label = labels[node];
                let mut best_mass = f32::NEG_INFINITY;
                for (label, mass) in masses {
                    if mass > best_mass || (mass == best_mass && label < best_label) {
                        best_mass = mass;
                        best_label = label;
                    }
                }
                if best_label != labels[node] {
                    labels[node] = best_label;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        labels
    }

    pub(crate) fn split_members(
        members: &[usize],
        adjacency: &[Vec<(usize, f32)>],
    ) -> Vec<Vec<usize>> {
        if members.len() < 2 {
            return vec![members.to_vec()];
        }
        let inside: HashMap<usize, usize> = members
            .iter()
            .enumerate()
            .map(|(next, node)| (*node, next))
            .collect();
        let mut sub: Vec<Vec<(usize, f32)>> = vec![Vec::new(); members.len()];
        let mut has_edge = false;
        for (next, node) in members.iter().enumerate() {
            for (neighbour, weight) in &adjacency[*node] {
                if let Some(sub_index) = inside.get(neighbour) {
                    sub[next].push((*sub_index, *weight));
                    has_edge = true;
                }
            }
        }
        if !has_edge {
            return members.iter().map(|node| vec![*node]).collect();
        }
        let labels = Self::propagate(&sub);
        let mut grouped: HashMap<usize, Vec<usize>> = HashMap::new();
        for (next, label) in labels.into_iter().enumerate() {
            grouped.entry(label).or_default().push(members[next]);
        }
        if grouped.len() <= 1 {
            return vec![members.to_vec()];
        }
        grouped.into_values().collect()
    }

    /// One entry per community holding its hub and size, in id order.
    ///
    /// The hub is the highest-degree member with index order breaking ties,
    /// so the container title derived from it never wobbles between runs.
    pub fn community_summary(&self, assignment: &[usize]) -> Vec<CommunityInfo> {
        if assignment.len() != self.nodes.len() {
            return Vec::new();
        }
        let degrees = self.degrees();
        let mut members: HashMap<usize, Vec<usize>> = HashMap::new();
        for (node, community) in assignment.iter().enumerate() {
            members.entry(*community).or_default().push(node);
        }
        let mut summary: Vec<CommunityInfo> = members
            .into_iter()
            .map(|(id, mut nodes)| {
                nodes.sort_unstable_by(|left, right| {
                    degrees[*right]
                        .cmp(&degrees[*left])
                        .then_with(|| left.cmp(right))
                });
                let hub = nodes[0];
                CommunityInfo {
                    id,
                    hub,
                    size: nodes.len(),
                }
            })
            .collect();
        summary.sort_unstable_by_key(|info| info.id);
        summary
    }
}

/// True when the minimap overview should be shown.
///
/// Large answers always gain the overview; smaller ones show it once the
/// fitted bounds escape the viewport through zoom or pan. Fitted answers at
/// the default ceiling stay minimap-free.
pub fn minimap_visible(positions: &Positions, camera: &Camera, viewport: Vec2) -> bool {
    if positions.len() > MINIMAP_NODE_THRESHOLD {
        return true;
    }
    let Some(bounds) = graph_bounds(positions, 0.0) else {
        return false;
    };
    let view = world_viewport_rect(camera, viewport);
    let far = Point2::new(
        bounds.origin.x + bounds.size.x,
        bounds.origin.y + bounds.size.y,
    );
    let view_far = Point2::new(view.origin.x + view.size.x, view.origin.y + view.size.y);
    bounds.origin.x < view.origin.x
        || bounds.origin.y < view.origin.y
        || far.x > view_far.x
        || far.y > view_far.y
}
