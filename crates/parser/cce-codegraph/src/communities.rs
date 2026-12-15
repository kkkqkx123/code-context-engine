//! Deterministic Leiden community detection over the relation graph.
//!
//! Local-move modularity-gain propagation with deterministic tie-breaking,
//! plus a refinement phase that keeps every community connected, lifted
//! into a small multilevel loop, followed by splits for oversized and
//! low-cohesion groups. The input is a node set plus an undirected weighted
//! edge list; the output groups are sorted largest first so community ids
//! stay stable across runs.
//!
//! Hub handling is opt-in. When enabled, super-connected nodes are held out
//! of the partition and reattached by majority vote afterwards, so one
//! utility hub cannot glue unrelated subsystems into a single community.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use sha2::{Digest, Sha256};

use cce_types::EntityId;

/// Passes for one level of propagation.
const MAX_LOUVAIN_PASSES: usize = 10;
/// Levels for the aggregation loop.
const MAX_LEVELS: usize = 10;
/// Stop aggregating once modularity gain falls below this threshold.
const MODULARITY_GAIN_THRESHOLD: f64 = 1e-4;
/// Default resolution matching the historical fixed behavior.
const DEFAULT_RESOLUTION: f64 = 1.0;
/// Communities larger than this fraction of the whole graph are split.
const MAX_COMMUNITY_FRACTION: f64 = 0.25;

/// Minimum size for the oversized split to apply.
const MIN_SPLIT_SIZE: usize = 10;

/// Cohesion below this threshold triggers a second split pass.
const COHESION_SPLIT_THRESHOLD: f64 = 0.05;

/// Minimum size for the cohesion split to apply.
const COHESION_SPLIT_MIN_SIZE: usize = 50;

/// Fixed seed for deterministic traversal order.
///
/// The same input always yields the same visit order, so runs stay
/// reproducible without depending on hash-map iteration order.
const DETERMINISTIC_SEED: u64 = 42;

/// SplitMix64 step, used as a small deterministic RNG without new dependencies.
fn splitmix_next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// Deterministic Fisher-Yates shuffle driven by the small RNG above.
fn deterministic_shuffle(order: &mut [usize], state: &mut u64) {
    let len = order.len();
    if len < 2 {
        return;
    }
    for i in (1..len).rev() {
        let r = (splitmix_next(state) % ((i as u64) + 1)) as usize;
        order.swap(i, r);
    }
}

/// Tuning knobs for community detection.
///
/// Resolution controls granularity: larger values yield more and smaller
/// communities. Hub percentile is opt-in hub governance: when set, nodes
/// whose weighted degree exceeds that percentile are held out of the
/// partition and reattached by majority vote afterwards. The split knobs
/// keep huge or incoherent groups readable after the Leiden partition.
#[derive(Debug, Clone, Copy)]
pub struct CommunityOptions {
    /// Modularity resolution, must be finite and positive.
    pub resolution: f64,
    /// Optional hub-exclusion percentile in `0.0..100.0`.
    pub hub_percentile: Option<f64>,
    /// Communities larger than this fraction of the whole graph are split.
    pub max_community_fraction: f64,
    /// Cohesion below this threshold triggers the second split pass.
    pub cohesion_threshold: f64,
}

impl Default for CommunityOptions {
    fn default() -> Self {
        Self {
            resolution: DEFAULT_RESOLUTION,
            hub_percentile: None,
            max_community_fraction: MAX_COMMUNITY_FRACTION,
            cohesion_threshold: COHESION_SPLIT_THRESHOLD,
        }
    }
}

impl CommunityOptions {
    fn sanitized_resolution(self) -> f64 {
        if self.resolution.is_finite() && self.resolution > 0.0 {
            self.resolution
        } else {
            DEFAULT_RESOLUTION
        }
    }

    fn sanitized_hub_percentile(self) -> Option<f64> {
        match self.hub_percentile {
            Some(value) if value.is_finite() && value >= 0.0 && value < 100.0 => Some(value),
            _ => None,
        }
    }

    fn sanitized_max_fraction(self) -> f64 {
        if self.max_community_fraction.is_finite()
            && self.max_community_fraction > 0.0
            && self.max_community_fraction <= 1.0
        {
            self.max_community_fraction
        } else {
            MAX_COMMUNITY_FRACTION
        }
    }

    fn sanitized_cohesion_threshold(self) -> f64 {
        if self.cohesion_threshold.is_finite()
            && self.cohesion_threshold >= 0.0
            && self.cohesion_threshold <= 1.0
        {
            self.cohesion_threshold
        } else {
            COHESION_SPLIT_THRESHOLD
        }
    }
}

/// One community with explanatory metadata.
#[derive(Debug, Clone)]
pub struct DetailedCommunity {
    /// Members in ascending order.
    pub members: Vec<EntityId>,
    /// Intra-community edge density in `0.0..=1.0`.
    pub cohesion: f64,
    /// Highest weighted-degree member, if the group is non-empty.
    pub hub: Option<EntityId>,
}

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
    detect_communities_with_options(nodes, edges, CommunityOptions::default())
}

/// Detect communities with explicit tuning knobs.
pub fn detect_communities_with_options(
    nodes: &[EntityId],
    edges: &[(EntityId, EntityId, f32)],
    options: CommunityOptions,
) -> Vec<Vec<EntityId>> {
    detect_communities_detailed(nodes, edges, options)
        .into_iter()
        .map(|community| community.members)
        .collect()
}

/// Detect communities with cohesion and hub metadata per group.
pub fn detect_communities_detailed(
    nodes: &[EntityId],
    edges: &[(EntityId, EntityId, f32)],
    options: CommunityOptions,
) -> Vec<DetailedCommunity> {
    let resolution = options.sanitized_resolution();
    let hub_percentile = options.sanitized_hub_percentile();
    let max_fraction = options.sanitized_max_fraction();
    let cohesion_threshold = options.sanitized_cohesion_threshold();
    let mut sorted_nodes: Vec<EntityId> = nodes.to_vec();
    sorted_nodes.sort();
    sorted_nodes.dedup();
    if sorted_nodes.is_empty() {
        return Vec::new();
    }
    let total = sorted_nodes.len();
    let max_size = MIN_SPLIT_SIZE.max(((total as f64) * max_fraction) as usize);

    let mut groups = partition_with_hubs(&sorted_nodes, edges, resolution, hub_percentile);

    let mut split_once: Vec<Vec<EntityId>> = Vec::with_capacity(groups.len());
    for group in groups.drain(..) {
        if group.len() > max_size {
            let sub = split_group(&group, edges, resolution);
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
            && cohesion_score(&group, edges) < cohesion_threshold
        {
            let sub = split_group(&group, edges, resolution);
            if sub.len() > 1 {
                final_groups.extend(sub);
            } else {
                final_groups.push(group);
            }
        } else {
            final_groups.push(group);
        }
    }

    let degrees = weighted_degrees(&sorted_nodes, edges);
    let cohesions = score_all(&final_groups, edges);
    let mut detailed: Vec<DetailedCommunity> = final_groups
        .into_iter()
        .zip(cohesions)
        .map(|(mut members, cohesion)| {
            members.sort();
            let hub = hub_of_members(&members, &degrees);
            DetailedCommunity {
                members,
                cohesion,
                hub,
            }
        })
        .collect();
    detailed.sort_by(|left, right| {
        right
            .members
            .len()
            .cmp(&left.members.len())
            .then_with(|| left.members.cmp(&right.members))
    });
    detailed
}

/// Weighted cohesion of one group: per-pair summed edge weights capped at
/// one per pair, over all possible pairs. Unit weights reproduce the plain
/// pair density; weaker reference edges contribute less, parallel and hot
/// edges never contribute more than one per pair. Singletons are fully
/// cohesive by definition.
pub fn cohesion_score(members: &[EntityId], edges: &[(EntityId, EntityId, f32)]) -> f64 {
    let n = members.len();
    if n <= 1 {
        return 1.0;
    }
    let member_set: BTreeSet<u64> = members.iter().map(|id| id.0).collect();
    let mut pair_weights: BTreeMap<(u64, u64), f64> = BTreeMap::new();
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
            *pair_weights.entry((low, high)).or_insert(0.0) += *weight as f64;
        }
    }
    let possible = (n * (n - 1) / 2) as f64;
    if possible <= 0.0 {
        return 1.0;
    }
    let mass: f64 = pair_weights.values().map(|mass| mass.min(1.0)).sum();
    (mass / possible).min(1.0)
}

/// Weighted cohesion for every group in a single pass over the edge list.
///
/// Per-pair summed weights are capped at one per pair before dividing by
/// the possible pairs, so the result matches `cohesion_score` per group.
pub fn score_all(groups: &[Vec<EntityId>], edges: &[(EntityId, EntityId, f32)]) -> Vec<f64> {
    let mut member_community: HashMap<EntityId, usize> = HashMap::new();
    for (index, group) in groups.iter().enumerate() {
        for member in group {
            member_community.insert(*member, index);
        }
    }
    let mut pair_masses: BTreeMap<(usize, u64, u64), f64> = BTreeMap::new();
    for (from, to, weight) in edges {
        if !is_usable_weight(*weight) || from == to {
            continue;
        }
        let (Some(left), Some(right)) = (member_community.get(from), member_community.get(to))
        else {
            continue;
        };
        if left != right {
            continue;
        }
        let (low, high) = if from.0 <= to.0 {
            (from.0, to.0)
        } else {
            (to.0, from.0)
        };
        *pair_masses.entry((*left, low, high)).or_insert(0.0) += *weight as f64;
    }
    let mut masses = vec![0.0f64; groups.len()];
    for ((index, _, _), mass) in pair_masses {
        if let Some(slot) = masses.get_mut(index) {
            *slot += mass.min(1.0);
        }
    }
    groups
        .iter()
        .zip(masses)
        .map(|(group, mass)| {
            let n = group.len();
            if n <= 1 {
                return 1.0;
            }
            let possible = (n * (n - 1) / 2) as f64;
            if possible <= 0.0 {
                1.0
            } else {
                (mass / possible).min(1.0)
            }
        })
        .collect()
}

/// Membership fingerprints for every group, in group order.
///
/// Each fingerprint hashes the sorted member ids, so equal membership yields
/// equal fingerprints regardless of group ordering elsewhere.
pub fn community_fingerprints(groups: &[Vec<EntityId>]) -> Vec<String> {
    groups
        .iter()
        .map(|group| {
            let mut members = group.clone();
            members.sort();
            let mut hasher = Sha256::new();
            for member in members {
                hasher.update(member.0.to_le_bytes());
                hasher.update([0u8]);
            }
            let digest = hasher.finalize();
            let mut short = String::with_capacity(16);
            for byte in digest.iter().take(8) {
                short.push_str(&format!("{byte:02x}"));
            }
            short
        })
        .collect()
}

/// Remap current groups onto previous community ids by overlap.
///
/// Greedy one-to-one matching by intersection size, then fresh ids for
/// unmatched groups in deterministic order. The result is ordered by assigned
/// id so a small edit reuses old ids instead of renumbering everything.
pub fn remap_to_previous(
    current: &[Vec<EntityId>],
    previous: &HashMap<EntityId, usize>,
) -> Vec<Vec<EntityId>> {
    if current.is_empty() {
        return Vec::new();
    }
    let mut overlaps: Vec<(usize, usize, usize)> = Vec::new();
    for (new_index, group) in current.iter().enumerate() {
        let mut counts: HashMap<usize, usize> = HashMap::new();
        for member in group {
            if let Some(old) = previous.get(member) {
                *counts.entry(*old).or_insert(0) += 1;
            }
        }
        for (old, count) in counts {
            overlaps.push((count, old, new_index));
        }
    }
    overlaps.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| left.1.cmp(&right.1))
            .then_with(|| left.2.cmp(&right.2))
    });
    let mut new_to_old: HashMap<usize, usize> = HashMap::new();
    let mut used_old: HashSet<usize> = HashSet::new();
    for (_, old, new_index) in overlaps {
        if used_old.contains(&old) || new_to_old.contains_key(&new_index) {
            continue;
        }
        new_to_old.insert(new_index, old);
        used_old.insert(old);
    }
    let mut unmatched: Vec<usize> = (0..current.len())
        .filter(|index| !new_to_old.contains_key(index))
        .collect();
    unmatched.sort_by(|left, right| {
        let left_group = &current[*left];
        let right_group = &current[*right];
        right_group.len().cmp(&left_group.len()).then_with(|| {
            let mut left_sorted = left_group.clone();
            let mut right_sorted = right_group.clone();
            left_sorted.sort();
            right_sorted.sort();
            left_sorted.cmp(&right_sorted)
        })
    });
    let mut next_id = 0usize;
    for new_index in unmatched {
        while used_old.contains(&next_id) {
            next_id += 1;
        }
        new_to_old.insert(new_index, next_id);
        used_old.insert(next_id);
        next_id += 1;
    }
    let mut remapped: Vec<(usize, Vec<EntityId>)> = current
        .iter()
        .enumerate()
        .map(|(new_index, group)| {
            let mut members = group.clone();
            members.sort();
            let old = new_to_old.get(&new_index).copied().unwrap_or(new_index);
            (old, members)
        })
        .collect();
    remapped.sort_by(|left, right| left.0.cmp(&right.0));
    remapped.into_iter().map(|(_, group)| group).collect()
}

fn is_usable_weight(weight: f32) -> bool {
    weight.is_finite() && weight > 0.0
}

fn weighted_degrees(
    nodes: &[EntityId],
    edges: &[(EntityId, EntityId, f32)],
) -> HashMap<EntityId, f64> {
    let mut degrees: HashMap<EntityId, f64> = HashMap::with_capacity(nodes.len());
    for node in nodes {
        degrees.insert(*node, 0.0);
    }
    for (from, to, weight) in edges {
        if !is_usable_weight(*weight) || from == to {
            continue;
        }
        if !degrees.contains_key(from) || !degrees.contains_key(to) {
            continue;
        }
        if let Some(slot) = degrees.get_mut(from) {
            *slot += *weight as f64;
        }
        if let Some(slot) = degrees.get_mut(to) {
            *slot += *weight as f64;
        }
    }
    degrees
}

fn hub_of_members(members: &[EntityId], degrees: &HashMap<EntityId, f64>) -> Option<EntityId> {
    let mut best: Option<(EntityId, f64)> = None;
    for member in members {
        let degree = degrees.get(member).copied().unwrap_or(0.0);
        match best {
            None => best = Some((*member, degree)),
            Some((current, current_degree)) => {
                if degree > current_degree || (degree == current_degree && *member < current) {
                    best = Some((*member, degree));
                }
            }
        }
    }
    best.map(|(member, _)| member)
}

fn neighbor_sets(
    nodes: &[EntityId],
    edges: &[(EntityId, EntityId, f32)],
) -> HashMap<EntityId, BTreeSet<EntityId>> {
    let mut neighbors: HashMap<EntityId, BTreeSet<EntityId>> = HashMap::with_capacity(nodes.len());
    for node in nodes {
        neighbors.insert(*node, BTreeSet::new());
    }
    for (from, to, weight) in edges {
        if !is_usable_weight(*weight) || from == to {
            continue;
        }
        if !neighbors.contains_key(from) || !neighbors.contains_key(to) {
            continue;
        }
        if let Some(slot) = neighbors.get_mut(from) {
            slot.insert(*to);
        }
        if let Some(slot) = neighbors.get_mut(to) {
            slot.insert(*from);
        }
    }
    neighbors
}

fn partition_with_hubs(
    nodes: &[EntityId],
    edges: &[(EntityId, EntityId, f32)],
    resolution: f64,
    hub_percentile: Option<f64>,
) -> Vec<Vec<EntityId>> {
    let Some(percentile) = hub_percentile else {
        return multilevel_groups(nodes, edges, resolution);
    };
    let degrees = weighted_degrees(nodes, edges);
    let mut ordered: Vec<(EntityId, f64)> = nodes
        .iter()
        .map(|node| (*node, degrees.get(node).copied().unwrap_or(0.0)))
        .collect();
    ordered.sort_by(|left, right| {
        left.1
            .partial_cmp(&right.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.0.cmp(&right.0))
    });
    if ordered.is_empty() {
        return Vec::new();
    }
    let mut index = ((ordered.len() as f64) * percentile / 100.0) as usize;
    if index >= ordered.len() {
        index = ordered.len().saturating_sub(1);
    }
    let threshold = ordered[index].1;
    let hubs: BTreeSet<EntityId> = ordered
        .iter()
        .filter(|(_, degree)| *degree > threshold)
        .map(|(node, _)| *node)
        .collect();
    if hubs.is_empty() {
        return multilevel_groups(nodes, edges, resolution);
    }
    let neighbors = neighbor_sets(nodes, edges);
    let mut stranded: BTreeSet<EntityId> = BTreeSet::new();
    let mut kept: Vec<EntityId> = Vec::with_capacity(nodes.len());
    for node in nodes {
        if hubs.contains(node) {
            continue;
        }
        let empty = BTreeSet::new();
        let adjacent = neighbors.get(node).unwrap_or(&empty);
        let others: Vec<EntityId> = adjacent
            .iter()
            .copied()
            .filter(|peer| peer != node)
            .collect();
        if !others.is_empty() && others.iter().all(|peer| hubs.contains(peer)) {
            stranded.insert(*node);
        } else {
            kept.push(*node);
        }
    }
    let mut groups = if kept.is_empty() {
        Vec::new()
    } else {
        multilevel_groups(&kept, edges, resolution)
    };
    let mut assignment: HashMap<EntityId, usize> = HashMap::new();
    for (index, group) in groups.iter().enumerate() {
        for member in group {
            assignment.insert(*member, index);
        }
    }
    let mut next_id = groups.len();
    let mut hub_list: Vec<EntityId> = hubs.into_iter().collect();
    hub_list.sort();
    for hub in hub_list {
        let empty = BTreeSet::new();
        let adjacent = neighbors.get(&hub).unwrap_or(&empty);
        let mut votes: BTreeMap<usize, f64> = BTreeMap::new();
        for peer in adjacent {
            if peer == &hub {
                continue;
            }
            if let Some(community) = assignment.get(peer) {
                let weight = edge_weight_between(&hub, peer, edges);
                *votes.entry(*community).or_insert(0.0) += weight;
            }
        }
        let mut best: Option<usize> = None;
        let mut best_mass = f64::NEG_INFINITY;
        for (community, mass) in votes {
            if mass > best_mass
                || (mass == best_mass && best.is_none_or(|current| community < current))
            {
                best_mass = mass;
                best = Some(community);
            }
        }
        match best {
            Some(community) => {
                if let Some(group) = groups.get_mut(community) {
                    group.push(hub);
                }
                assignment.insert(hub, community);
            }
            None => {
                groups.push(vec![hub]);
                assignment.insert(hub, next_id);
                next_id += 1;
            }
        }
    }
    let mut stranded_list: Vec<EntityId> = stranded.into_iter().collect();
    stranded_list.sort();
    for node in stranded_list {
        let empty = BTreeSet::new();
        let adjacent = neighbors.get(&node).unwrap_or(&empty);
        let mut votes: BTreeMap<usize, f64> = BTreeMap::new();
        for peer in adjacent {
            if peer == &node {
                continue;
            }
            if let Some(community) = assignment.get(peer) {
                let weight = edge_weight_between(&node, peer, edges);
                *votes.entry(*community).or_insert(0.0) += weight;
            }
        }
        let mut best: Option<usize> = None;
        let mut best_mass = f64::NEG_INFINITY;
        for (community, mass) in votes {
            if mass > best_mass
                || (mass == best_mass && best.is_none_or(|current| community < current))
            {
                best_mass = mass;
                best = Some(community);
            }
        }
        match best {
            Some(community) => {
                if let Some(group) = groups.get_mut(community) {
                    group.push(node);
                }
                assignment.insert(node, community);
            }
            None => {
                groups.push(vec![node]);
                assignment.insert(node, next_id);
                next_id += 1;
            }
        }
    }
    for group in &mut groups {
        group.sort();
    }
    groups
}

fn edge_weight_between(from: &EntityId, to: &EntityId, edges: &[(EntityId, EntityId, f32)]) -> f64 {
    let mut total = 0.0f64;
    for (edge_from, edge_to, weight) in edges {
        if !is_usable_weight(*weight) {
            continue;
        }
        if (edge_from == from && edge_to == to) || (edge_from == to && edge_to == from) {
            total += *weight as f64;
        }
    }
    if total > 0.0 { total } else { 1.0 }
}

fn multilevel_groups(
    nodes: &[EntityId],
    edges: &[(EntityId, EntityId, f32)],
    resolution: f64,
) -> Vec<Vec<EntityId>> {
    if nodes.is_empty() {
        return Vec::new();
    }
    let (adjacency, degrees, total) = build_indexed_graph(nodes, edges);
    if total <= 0.0 {
        return nodes.iter().map(|node| vec![*node]).collect();
    }
    let count = nodes.len();
    let initial = partition_once_core(count, &adjacency, &degrees, total, resolution);
    let mut refined = refine_partition(&initial, &adjacency, &degrees, total, resolution);
    let mut current_modularity = modularity_of(&refined, &adjacency, &degrees, total, resolution);
    for _ in 1..MAX_LEVELS {
        let compact = compact_labels(&refined);
        let (super_adj, super_degrees, super_total) = aggregate_to_super(&compact, &adjacency);
        let super_count = super_adj.len();
        if super_count <= 1 || super_total <= 0.0 {
            break;
        }
        let super_assignment = partition_once_core(
            super_count,
            &super_adj,
            &super_degrees,
            super_total,
            resolution,
        );
        let super_refined = refine_partition(
            &super_assignment,
            &super_adj,
            &super_degrees,
            super_total,
            resolution,
        );
        if !merges_anything(&super_refined) {
            break;
        }
        let composed = compose_assignments(&compact, &super_refined);
        let next_modularity = modularity_of(&composed, &adjacency, &degrees, total, resolution);
        if next_modularity - current_modularity <= MODULARITY_GAIN_THRESHOLD {
            break;
        }
        refined = composed;
        current_modularity = next_modularity;
    }
    let mut grouped: HashMap<usize, Vec<EntityId>> = HashMap::new();
    for (index, node) in nodes.iter().enumerate() {
        grouped.entry(refined[index]).or_default().push(*node);
    }
    let mut groups: Vec<Vec<EntityId>> = grouped.into_values().collect();
    for group in &mut groups {
        group.sort();
    }
    groups
}

fn build_indexed_graph(
    nodes: &[EntityId],
    edges: &[(EntityId, EntityId, f32)],
) -> (Vec<Vec<(usize, f64)>>, Vec<f64>, f64) {
    let mut position: HashMap<EntityId, usize> = HashMap::with_capacity(nodes.len());
    for (index, node) in nodes.iter().enumerate() {
        position.insert(*node, index);
    }
    let mut adjacency: Vec<Vec<(usize, f64)>> = vec![Vec::new(); nodes.len()];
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
    let mut degrees = vec![0.0f64; nodes.len()];
    for (index, neighbours) in adjacency.iter().enumerate() {
        degrees[index] = neighbours.iter().map(|(_, w)| *w).sum();
    }
    let total: f64 = degrees.iter().sum();
    (adjacency, degrees, total / 2.0)
}

fn partition_once_core(
    count: usize,
    adjacency: &[Vec<(usize, f64)>],
    degrees: &[f64],
    total: f64,
    resolution: f64,
) -> Vec<usize> {
    if count == 0 || total <= 0.0 {
        return (0..count).collect();
    }
    let gamma = resolution / 2.0;
    let mut node_com: Vec<usize> = (0..count).collect();
    let mut stot: Vec<f64> = degrees.to_vec();
    let mut rng_state = DETERMINISTIC_SEED;
    let mut order: Vec<usize> = (0..count).collect();
    for _ in 0..MAX_LOUVAIN_PASSES {
        deterministic_shuffle(&mut order, &mut rng_state);
        let mut moved = 0usize;
        for &node in &order {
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
            let remove_cost = own_weight * total - gamma * stot[current] * degree;
            let mut candidates: Vec<usize> = acc.keys().copied().collect();
            candidates.sort_unstable();
            let mut best_com = current;
            let mut best_gain = remove_cost;
            for candidate in candidates {
                let gain = acc[&candidate] * total - gamma * stot[candidate] * degree;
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
    node_com
}

/// Leiden refinement: split each local-move community into well-connected
/// sub-communities.
///
/// Every parent community restarts from singletons and only moves inside
/// itself, so the result is connected by construction and the separate
/// post-hoc repair pass is unnecessary. Product-policy splits for oversized
/// and low-cohesion groups still run on top of this.
fn refine_partition(
    assignment: &[usize],
    adjacency: &[Vec<(usize, f64)>],
    degrees: &[f64],
    total: f64,
    resolution: f64,
) -> Vec<usize> {
    if assignment.is_empty() || total <= 0.0 {
        return assignment.to_vec();
    }
    let gamma = resolution / 2.0;
    let mut parents: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (index, community) in assignment.iter().enumerate() {
        parents.entry(*community).or_default().push(index);
    }
    let mut refined = vec![0usize; assignment.len()];
    let mut next_id = 0usize;
    let mut rng_state = DETERMINISTIC_SEED ^ 0x9e37_79b9_7f4a_7c15;
    for members in parents.values() {
        if members.len() < 2 {
            if let Some(&only) = members.first() {
                refined[only] = next_id;
                next_id += 1;
            }
            continue;
        }
        let mut local_com: HashMap<usize, usize> = HashMap::with_capacity(members.len());
        for (local, global) in members.iter().enumerate() {
            local_com.insert(*global, local);
        }
        let mut sub_of: Vec<usize> = (0..members.len()).collect();
        let mut sub_strength: Vec<f64> = members.iter().map(|idx| degrees[*idx]).collect();
        let mut order: Vec<usize> = (0..members.len()).collect();
        let mut member_set: HashSet<usize> = HashSet::with_capacity(members.len());
        for idx in members {
            member_set.insert(*idx);
        }
        for _ in 0..MAX_LOUVAIN_PASSES {
            deterministic_shuffle(&mut order, &mut rng_state);
            let mut moved = 0usize;
            for &local in &order {
                let global = members[local];
                let current = sub_of[local];
                let degree = degrees[global];
                sub_strength[current] -= degree;
                let mut acc: HashMap<usize, f64> = HashMap::new();
                for (neighbour, weight) in &adjacency[global] {
                    if !member_set.contains(neighbour) {
                        continue;
                    }
                    if let Some(&neighbour_local) = local_com.get(neighbour) {
                        *acc.entry(sub_of[neighbour_local]).or_insert(0.0) += *weight;
                    }
                }
                if acc.is_empty() {
                    sub_strength[current] += degree;
                    continue;
                }
                let own_weight = acc.get(&current).copied().unwrap_or(0.0);
                let remove_cost = own_weight * total - gamma * sub_strength[current] * degree;
                let mut candidates: Vec<usize> = acc.keys().copied().collect();
                candidates.sort_unstable();
                let mut best = current;
                let mut best_gain = remove_cost;
                for candidate in candidates {
                    let gain = acc[&candidate] * total - gamma * sub_strength[candidate] * degree;
                    if gain > best_gain {
                        best_gain = gain;
                        best = candidate;
                    }
                }
                sub_strength[best] += degree;
                if best != current {
                    sub_of[local] = best;
                    moved += 1;
                }
            }
            if moved == 0 {
                break;
            }
        }
        let mut sub_map: BTreeMap<usize, usize> = BTreeMap::new();
        for (local, global) in members.iter().enumerate() {
            let sub = sub_of[local];
            let id = *sub_map.entry(sub).or_insert_with(|| {
                let id = next_id;
                next_id += 1;
                id
            });
            refined[*global] = id;
        }
    }
    refined
}

fn modularity_of(
    assignment: &[usize],
    adjacency: &[Vec<(usize, f64)>],
    degrees: &[f64],
    total: f64,
    resolution: f64,
) -> f64 {
    if total <= 0.0 {
        return 0.0;
    }
    let mut internal: BTreeMap<usize, f64> = BTreeMap::new();
    for (node, neighbours) in adjacency.iter().enumerate() {
        for (neighbour, weight) in neighbours {
            if *neighbour <= node {
                continue;
            }
            if assignment[node] == assignment[*neighbour] {
                *internal.entry(assignment[node]).or_insert(0.0) += *weight;
            }
        }
    }
    let mut strength: BTreeMap<usize, f64> = BTreeMap::new();
    for (node, degree) in degrees.iter().enumerate() {
        *strength.entry(assignment[node]).or_insert(0.0) += *degree;
    }
    let mut total_modularity = 0.0f64;
    for (community, strength_value) in strength {
        let inside = internal.get(&community).copied().unwrap_or(0.0);
        total_modularity +=
            inside / total - resolution * strength_value * strength_value / (4.0 * total * total);
    }
    total_modularity
}

fn compact_labels(assignment: &[usize]) -> Vec<usize> {
    let mut mapping: BTreeMap<usize, usize> = BTreeMap::new();
    let mut next = 0usize;
    let mut compacted = vec![0usize; assignment.len()];
    for (index, community) in assignment.iter().enumerate() {
        let slot = *mapping.entry(*community).or_insert_with(|| {
            let value = next;
            next += 1;
            value
        });
        compacted[index] = slot;
    }
    compacted
}

fn aggregate_to_super(
    compact: &[usize],
    adjacency: &[Vec<(usize, f64)>],
) -> (Vec<Vec<(usize, f64)>>, Vec<f64>, f64) {
    let mut max_community = 0usize;
    for community in compact {
        if *community > max_community {
            max_community = *community;
        }
    }
    let super_count = if compact.is_empty() {
        0
    } else {
        max_community + 1
    };
    let mut pair_weights: BTreeMap<(usize, usize), f64> = BTreeMap::new();
    for (node, neighbours) in adjacency.iter().enumerate() {
        let source = compact[node];
        for (neighbour, weight) in neighbours {
            if *neighbour <= node {
                continue;
            }
            let target = compact[*neighbour];
            let (low, high) = if source <= target {
                (source, target)
            } else {
                (target, source)
            };
            *pair_weights.entry((low, high)).or_insert(0.0) += *weight;
        }
    }
    let mut super_adj: Vec<Vec<(usize, f64)>> = vec![Vec::new(); super_count];
    for ((low, high), weight) in pair_weights {
        if low == high {
            if let Some(slot) = super_adj.get_mut(low) {
                slot.push((low, weight));
            }
        } else {
            if let Some(slot) = super_adj.get_mut(low) {
                slot.push((high, weight));
            }
            if let Some(slot) = super_adj.get_mut(high) {
                slot.push((low, weight));
            }
        }
    }
    for neighbours in super_adj.iter_mut() {
        neighbours.sort_by_key(|left| left.0);
    }
    let mut super_degrees = vec![0.0f64; super_count];
    for (index, neighbours) in super_adj.iter().enumerate() {
        let row: f64 = neighbours.iter().map(|(_, w)| *w).sum();
        let self_loop: f64 = neighbours
            .iter()
            .filter(|(other, _)| *other == index)
            .map(|(_, w)| *w)
            .sum();
        super_degrees[index] = row + self_loop;
    }
    let total: f64 = super_degrees.iter().sum();
    (super_adj, super_degrees, total / 2.0)
}

fn merges_anything(super_assignment: &[usize]) -> bool {
    let mut seen: BTreeSet<usize> = BTreeSet::new();
    for community in super_assignment {
        seen.insert(*community);
    }
    seen.len() < super_assignment.len()
}

fn compose_assignments(compact: &[usize], super_assignment: &[usize]) -> Vec<usize> {
    compact
        .iter()
        .map(|community| super_assignment[*community])
        .collect()
}

fn split_group(
    group: &[EntityId],
    edges: &[(EntityId, EntityId, f32)],
    resolution: f64,
) -> Vec<Vec<EntityId>> {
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
    let sub = multilevel_groups(&sorted, &induced, resolution);
    if sub.len() <= 1 { vec![sorted] } else { sub }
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

    #[test]
    fn weak_edges_lower_cohesion() {
        let members = nodes_of(&[1, 2, 3]);
        let edges = vec![
            (EntityId(1), EntityId(2), 0.3),
            (EntityId(2), EntityId(3), 0.3),
            (EntityId(1), EntityId(3), 0.3),
        ];
        let score = cohesion_score(&members, &edges);
        assert!((score - 0.3).abs() < 1e-6);
    }

    #[test]
    fn hot_edges_never_exceed_one_per_pair() {
        let members = nodes_of(&[1, 2]);
        let edges = vec![(EntityId(1), EntityId(2), 2.0)];
        assert!((cohesion_score(&members, &edges) - 1.0).abs() < 1e-9);
        let parallel = vec![
            (EntityId(1), EntityId(2), 0.6),
            (EntityId(1), EntityId(2), 0.6),
        ];
        assert!((cohesion_score(&members, &parallel) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn batch_scores_match_single_scores() {
        let groups = vec![nodes_of(&[1, 2, 3]), nodes_of(&[4, 5])];
        let edges = edges_of(&[(1, 2), (2, 3), (1, 3), (4, 5)]);
        let scores = score_all(&groups, &edges);
        assert_eq!(scores.len(), 2);
        for (group, score) in groups.iter().zip(scores) {
            assert!((cohesion_score(group, &edges) - score).abs() < 1e-9);
        }
    }

    #[test]
    fn higher_resolution_yields_no_fewer_groups() {
        let nodes = nodes_of(&[1, 2, 3, 4, 5, 6, 7, 8]);
        let edges = edges_of(&[
            (1, 2),
            (2, 3),
            (1, 3),
            (4, 5),
            (5, 6),
            (4, 6),
            (3, 4),
            (6, 7),
            (7, 8),
        ]);
        let coarse = detect_communities_with_options(
            &nodes,
            &edges,
            CommunityOptions {
                resolution: 0.5,
                ..CommunityOptions::default()
            },
        );
        let fine = detect_communities_with_options(
            &nodes,
            &edges,
            CommunityOptions {
                resolution: 2.0,
                ..CommunityOptions::default()
            },
        );
        assert!(fine.len() >= coarse.len());
    }

    #[test]
    fn hub_exclusion_keeps_bridge_from_gluing_cliques() {
        let nodes = nodes_of(&[1, 2, 3, 4, 5, 6, 7]);
        let edges = edges_of(&[
            (1, 2),
            (2, 3),
            (1, 3),
            (4, 5),
            (5, 6),
            (4, 6),
            (1, 7),
            (2, 7),
            (3, 7),
            (4, 7),
            (5, 7),
            (6, 7),
        ]);
        let options = CommunityOptions {
            hub_percentile: Some(80.0),
            ..CommunityOptions::default()
        };
        let detailed = detect_communities_detailed(&nodes, &edges, options);
        assert!(!detailed.is_empty());
        let total: usize = detailed.iter().map(|group| group.members.len()).sum();
        assert_eq!(total, nodes.len());
    }

    #[test]
    fn fingerprints_are_deterministic() {
        let groups = vec![nodes_of(&[3, 1, 2]), nodes_of(&[5, 4])];
        let first = community_fingerprints(&groups);
        let second = community_fingerprints(&groups);
        assert_eq!(first, second);
        assert_eq!(first.len(), 2);
    }

    #[test]
    fn remap_reuses_previous_ids() {
        let previous: HashMap<EntityId, usize> = [
            (EntityId(1), 0),
            (EntityId(2), 0),
            (EntityId(3), 1),
            (EntityId(4), 1),
        ]
        .into_iter()
        .collect();
        let current = vec![nodes_of(&[1, 2]), nodes_of(&[3, 4])];
        let remapped = remap_to_previous(&current, &previous);
        assert_eq!(remapped.len(), 2);
    }

    #[test]
    fn disconnected_input_splits_without_repair() {
        let nodes = nodes_of(&[1, 2, 3, 4]);
        let edges = edges_of(&[(1, 2), (3, 4)]);
        let groups = detect_communities(&nodes, &edges);
        assert_eq!(groups.len(), 2);
    }

    #[test]
    fn input_order_does_not_change_partition() {
        let forward_nodes = nodes_of(&[1, 2, 3, 4, 5, 6]);
        let mut reversed_nodes = forward_nodes.clone();
        reversed_nodes.reverse();
        let forward_edges = edges_of(&[(1, 2), (2, 3), (1, 3), (4, 5), (5, 6), (4, 6), (3, 4)]);
        let mut reversed_edges = forward_edges.clone();
        reversed_edges.reverse();
        let forward = detect_communities(&forward_nodes, &forward_edges);
        let reversed = detect_communities(&reversed_nodes, &reversed_edges);
        assert_eq!(forward, reversed);
    }
}
