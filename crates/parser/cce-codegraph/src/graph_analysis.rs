//! Whole-graph analysis: bounded streaming scans and the published
//! analysis snapshot.
//!
//! Query paths that need the complete relation graph either project from a
//! published [`RelationAnalysisSnapshot`] or walk the snapshot through a
//! [`GraphScan`] governed by an explicit [`GraphScanLimits`] budget. The
//! snapshot precomputation itself runs at publication time over the complete
//! graph and is not subject to the per-query shard budget.

use std::collections::{HashMap, HashSet};
use std::fmt;

use cce_types::relation::{CallContext, RelationType, edge_load};
use cce_types::{
    AnalysisCommunity, AnalysisEntityMetrics, DEFAULT_ANALYSIS_MAX_CYCLES, EntityId,
    RelationAnalysisSnapshot, ResolvedRelation, StorageError,
};

use crate::communities::{CommunityOptions, detect_communities_detailed};
use crate::index::snapshot_index::LayeredSnapshotIndex;

/// Default cap on intermediate nodes retained by a filtered graph scan.
pub const DEFAULT_GRAPH_SCAN_MAX_NODES: usize = 200_000;
/// Default cap on intermediate edges retained by a filtered graph scan.
pub const DEFAULT_GRAPH_SCAN_MAX_EDGES: usize = 500_000;

/// Resource dimension that a graph scan can exhaust.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphScanResource {
    /// Shards loaded by one scan.
    Shards,
    /// Intermediate nodes retained by one scan.
    Nodes,
    /// Intermediate edges retained by one scan.
    Edges,
}

impl GraphScanResource {
    /// Stable label used in error details.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Shards => "shards",
            Self::Nodes => "nodes",
            Self::Edges => "edges",
        }
    }
}

/// A scan budget was exhausted before the graph could be assembled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphScanBudgetExceeded {
    /// Dimension that ran out.
    pub resource: GraphScanResource,
    /// Configured limit.
    pub limit: usize,
    /// Amount the scan needed to proceed.
    pub required: usize,
}

impl fmt::Display for GraphScanBudgetExceeded {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "graph scan exceeded the {} budget: needs {}, limit is {}; \
             raise the limit or rely on the published analysis snapshot",
            self.resource.as_str(),
            self.required,
            self.limit
        )
    }
}

impl std::error::Error for GraphScanBudgetExceeded {}

/// Error raised by a bounded graph scan.
#[derive(Debug)]
pub enum GraphScanError {
    /// A configured budget was exhausted.
    Budget(GraphScanBudgetExceeded),
    /// The underlying shard store failed.
    Storage(StorageError),
}

impl fmt::Display for GraphScanError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Budget(exceeded) => exceeded.fmt(formatter),
            Self::Storage(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for GraphScanError {}

impl From<StorageError> for GraphScanError {
    fn from(error: StorageError) -> Self {
        Self::Storage(error)
    }
}

/// Explicit budget of one graph scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GraphScanLimits {
    /// Maximum shards one scan may load.
    pub max_shards: usize,
    /// Maximum intermediate nodes retained.
    pub max_nodes: usize,
    /// Maximum intermediate edges retained.
    pub max_edges: usize,
}

impl Default for GraphScanLimits {
    fn default() -> Self {
        Self {
            max_shards: cce_types::relation::DEFAULT_SHARD_QUERY_SHARDS,
            max_nodes: DEFAULT_GRAPH_SCAN_MAX_NODES,
            max_edges: DEFAULT_GRAPH_SCAN_MAX_EDGES,
        }
    }
}

impl GraphScanLimits {
    /// Limits derived from a snapshot's shard budget and the default node and
    /// edge caps.
    pub fn for_snapshot(snapshot: &LayeredSnapshotIndex) -> Self {
        Self {
            max_shards: snapshot.shard_query_limit(),
            ..Self::default()
        }
    }
}

/// Compact relation edge admitted to a graph scan.
#[derive(Debug, Clone)]
pub struct ScannedEdge {
    /// Source entity.
    pub caller: EntityId,
    /// Resolved target entity, when the relation resolved internally.
    pub callee: Option<EntityId>,
    /// Relation type.
    pub relation_type: RelationType,
    /// Aggregated call frequency.
    pub call_frequency: u64,
    /// Whether the relation points outside the indexed project.
    pub is_external: bool,
    /// Whether the edge carries extracted (direct call) confidence.
    pub extracted: bool,
    /// Call-site byte range for call-class edges, used for delta identity.
    pub callsite: Option<(usize, usize)>,
    /// Target name for edges without a resolved callee.
    pub target_name: Option<String>,
}

impl ScannedEdge {
    fn from_relation(relation: &ResolvedRelation) -> Self {
        let inferred_direct = relation.relation_type.is_call()
            && matches!(relation.call_context, CallContext::Direct);
        Self {
            caller: relation.caller,
            callee: relation.callee_id,
            relation_type: relation.relation_type,
            call_frequency: relation.call_frequency,
            is_external: relation.is_external,
            extracted: inferred_direct,
            callsite: relation
                .relation_type
                .is_call()
                .then_some((relation.span.start_byte, relation.span.end_byte)),
            target_name: relation
                .callee_id
                .is_none()
                .then(|| relation.callee_name.clone()),
        }
    }

    /// Confidence multiplier applied to this edge in community weighting.
    ///
    /// Extracted evidence counts fully; weaker evidence counts at the
    /// inferred scale. Externality attenuates separately: an external edge
    /// never counts above the inferred scale, even when extracted.
    pub fn confidence_scale(&self, inferred_scale: f32) -> f32 {
        let scale = if inferred_scale.is_finite() && inferred_scale >= 0.0 {
            inferred_scale.min(1.0)
        } else {
            0.5
        };
        if self.extracted && !self.is_external {
            1.0
        } else {
            scale
        }
    }
}

/// Complete, filter-independent projection of one merged relation snapshot.
#[derive(Debug, Default)]
pub struct GraphScan {
    /// Every entity id in ascending order.
    pub nodes: Vec<EntityId>,
    /// Every relation edge in the snapshot.
    pub edges: Vec<ScannedEdge>,
    /// Structural containment pairs `(parent, child)` from entity children.
    pub containment: Vec<(EntityId, EntityId)>,
}

/// Streaming reduction over one merged graph scan.
///
/// Nodes arrive before edges (base entities, then delta-added
/// entities), so a visitor's per-node state is complete before any
/// edge referencing it is visited. Delta removals are applied through
/// identity sets before streaming, never by filtering a materialized
/// edge collection.
pub trait GraphScanVisitor {
    fn on_node(&mut self, id: EntityId, children: &[EntityId]);
    fn on_edge(&mut self, edge: &ScannedEdge);
}

/// Identity of one scanned edge for delta overlay matching.
#[derive(Clone, PartialEq, Eq, Hash)]
struct EdgeKey {
    caller: EntityId,
    callee: Option<EntityId>,
    relation_type: RelationType,
    is_external: bool,
    callsite: Option<(usize, usize)>,
    target_name: Option<String>,
}

impl EdgeKey {
    fn from_relation(relation: &ResolvedRelation) -> Self {
        let scanned = ScannedEdge::from_relation(relation);
        Self::from_edge(&scanned)
    }

    fn from_edge(edge: &ScannedEdge) -> Self {
        Self {
            caller: edge.caller,
            callee: edge.callee,
            relation_type: edge.relation_type,
            is_external: edge.is_external,
            callsite: edge.callsite,
            target_name: edge.target_name.clone(),
        }
    }
}

/// Net effect of the delta chain as identity sets sized by the deltas,
/// replayed in delta order so add-then-remove and remove-then-re-add
/// sequences collapse to their final state.
struct DeltaOverlay {
    removed_entities: HashSet<EntityId>,
    added_entities: HashMap<EntityId, Vec<EntityId>>,
    removed_relations: HashSet<EdgeKey>,
    /// Base edges replaced by a delta re-add of the same identity.
    shadowed_relations: HashSet<EdgeKey>,
    added_relations: Vec<ScannedEdge>,
}

impl DeltaOverlay {
    fn build(deltas: &[std::sync::Arc<cce_types::SnapshotDelta>]) -> Self {
        let mut overlay = Self {
            removed_entities: HashSet::new(),
            added_entities: HashMap::new(),
            removed_relations: HashSet::new(),
            shadowed_relations: HashSet::new(),
            added_relations: Vec::new(),
        };
        for delta in deltas {
            for removed in &delta.removed_entities {
                overlay.added_entities.remove(removed);
                overlay
                    .added_relations
                    .retain(|edge| edge.caller != *removed);
                overlay.removed_entities.insert(*removed);
            }
            for added in &delta.added_entities {
                overlay.removed_entities.remove(&added.entity.id);
                overlay
                    .added_entities
                    .insert(added.entity.id, added.entity.children.clone());
            }
            for removed in &delta.removed_relations {
                let key = EdgeKey::from_relation(removed);
                overlay.shadowed_relations.remove(&key);
                overlay
                    .added_relations
                    .retain(|edge| EdgeKey::from_edge(edge) != key);
                overlay.removed_relations.insert(key);
            }
            for added in &delta.added_relations {
                let edge = ScannedEdge::from_relation(added);
                let key = EdgeKey::from_edge(&edge);
                if overlay.removed_relations.remove(&key) {
                    overlay.shadowed_relations.insert(key);
                }
                overlay.added_relations.push(edge);
            }
        }
        overlay
    }
}

/// Materializing visitor backing `scan_graph`: the publication path
/// shares the streaming scan implementation and its delta overlay.
struct CollectVisitor {
    node_children: HashMap<EntityId, Vec<EntityId>>,
    edges: Vec<ScannedEdge>,
}

impl GraphScanVisitor for CollectVisitor {
    fn on_node(&mut self, id: EntityId, children: &[EntityId]) {
        self.node_children.insert(id, children.to_vec());
    }

    fn on_edge(&mut self, edge: &ScannedEdge) {
        self.edges.push(edge.clone());
    }
}

impl CollectVisitor {
    fn finish(self) -> GraphScan {
        let mut nodes: Vec<EntityId> = self.node_children.keys().copied().collect();
        nodes.sort();
        let mut containment: Vec<(EntityId, EntityId)> = Vec::new();
        for (id, children) in &self.node_children {
            for child in children {
                if child != id {
                    containment.push((*id, *child));
                }
            }
        }
        containment.sort();
        containment.dedup();
        GraphScan {
            nodes,
            edges: self.edges,
            containment,
        }
    }
}

impl LayeredSnapshotIndex {
    /// Scan the merged graph under an explicit budget.
    pub fn scan_graph(&self, limits: GraphScanLimits) -> Result<GraphScan, GraphScanError> {
        self.scan_graph_with_limits(Some(limits))
    }

    /// Scan the merged graph without a query budget; publication-time
    /// precomputation only.
    pub fn scan_graph_complete(&self) -> GraphScan {
        self.scan_graph_with_limits(None)
            .expect("unbounded graph scan cannot fail")
    }

    /// Stream the merged graph through a visitor under an explicit
    /// budget. The budget counts emitted nodes and edges after the
    /// delta overlay; exhaustion is an explicit error, never a
    /// truncated reduction.
    pub fn scan_graph_visit<V: GraphScanVisitor>(
        &self,
        limits: GraphScanLimits,
        visitor: &mut V,
    ) -> Result<(), GraphScanError> {
        self.scan_graph_visit_impl(Some(limits), visitor)
    }

    fn scan_graph_with_limits(
        &self,
        limits: Option<GraphScanLimits>,
    ) -> Result<GraphScan, GraphScanError> {
        let mut collector = CollectVisitor {
            node_children: HashMap::new(),
            edges: Vec::new(),
        };
        self.scan_graph_visit_impl(limits, &mut collector)?;
        Ok(collector.finish())
    }

    fn scan_graph_visit_impl<V: GraphScanVisitor>(
        &self,
        limits: Option<GraphScanLimits>,
        visitor: &mut V,
    ) -> Result<(), GraphScanError> {
        if let Some(limits) = limits
            && let Some(shards) = self.base.scan_shard_count()
            && shards > limits.max_shards
        {
            return Err(GraphScanError::Budget(GraphScanBudgetExceeded {
                resource: GraphScanResource::Shards,
                limit: limits.max_shards,
                required: shards,
            }));
        }
        let overlay = DeltaOverlay::build(&self.deltas);
        let mut emitted_nodes = 0usize;
        let mut emitted_edges = 0usize;

        let mut truncated_nodes = false;
        self.base.for_each_entity_until(|id, entity| {
            if overlay.removed_entities.contains(&id) {
                return true;
            }
            if let Some(limits) = limits
                && emitted_nodes >= limits.max_nodes
            {
                truncated_nodes = true;
                return false;
            }
            emitted_nodes += 1;
            visitor.on_node(id, &entity.children);
            true
        });
        if truncated_nodes {
            let limit = limits.map(|limits| limits.max_nodes).unwrap_or_default();
            return Err(GraphScanError::Budget(GraphScanBudgetExceeded {
                resource: GraphScanResource::Nodes,
                limit,
                required: limit.saturating_add(1),
            }));
        }

        let mut added_ids: Vec<EntityId> = overlay.added_entities.keys().copied().collect();
        added_ids.sort();
        for id in added_ids {
            if let Some(limits) = limits
                && emitted_nodes >= limits.max_nodes
            {
                return Err(GraphScanError::Budget(GraphScanBudgetExceeded {
                    resource: GraphScanResource::Nodes,
                    limit: limits.max_nodes,
                    required: emitted_nodes + 1,
                }));
            }
            emitted_nodes += 1;
            let children = &overlay.added_entities[&id];
            visitor.on_node(id, children);
        }

        let mut truncated_edges = false;
        self.base.for_each_relation_group_complete(|_, relations| {
            for relation in relations {
                let edge = ScannedEdge::from_relation(relation);
                let key = EdgeKey::from_edge(&edge);
                if overlay.removed_entities.contains(&edge.caller)
                    || overlay.removed_relations.contains(&key)
                    || overlay.shadowed_relations.contains(&key)
                {
                    continue;
                }
                if let Some(limits) = limits
                    && emitted_edges >= limits.max_edges
                {
                    truncated_edges = true;
                    return false;
                }
                emitted_edges += 1;
                visitor.on_edge(&edge);
            }
            !truncated_edges
        });
        if truncated_edges {
            let limit = limits.map(|limits| limits.max_edges).unwrap_or_default();
            return Err(GraphScanError::Budget(GraphScanBudgetExceeded {
                resource: GraphScanResource::Edges,
                limit,
                required: limit.saturating_add(1),
            }));
        }

        for edge in &overlay.added_relations {
            if let Some(limits) = limits
                && emitted_edges >= limits.max_edges
            {
                return Err(GraphScanError::Budget(GraphScanBudgetExceeded {
                    resource: GraphScanResource::Edges,
                    limit: limits.max_edges,
                    required: emitted_edges + 1,
                }));
            }
            emitted_edges += 1;
            visitor.on_edge(edge);
        }
        Ok(())
    }
}

/// Build the analysis snapshot of a published generation.
pub fn build_analysis_snapshot(
    index: &LayeredSnapshotIndex,
    max_cycles: usize,
) -> RelationAnalysisSnapshot {
    let max_cycles = max_cycles.max(1);
    let scan = index.scan_graph_complete();
    let (components, metrics) = components_and_metrics(&scan);
    let communities = default_communities(&scan);
    let (entity_cycles, entity_cycles_truncated) = entity_cycles_from_scan(&scan, max_cycles);
    let (file_cycles, file_cycles_truncated) = file_cycles_from_index(index, max_cycles);
    RelationAnalysisSnapshot {
        components,
        metrics,
        communities,
        entity_cycles,
        file_cycles,
        entity_cycles_truncated,
        file_cycles_truncated,
    }
}

/// Analysis snapshot with the default candidate-cycle bound.
pub fn build_default_analysis_snapshot(index: &LayeredSnapshotIndex) -> RelationAnalysisSnapshot {
    build_analysis_snapshot(index, DEFAULT_ANALYSIS_MAX_CYCLES)
}

/// Union-find over dense node positions.
#[derive(Default)]
struct DisjointSet {
    parent: Vec<usize>,
}

impl DisjointSet {
    fn find(&mut self, mut node: usize) -> usize {
        while self.parent[node] != node {
            let next = self.parent[node];
            self.parent[node] = self.parent[next];
            node = next;
        }
        node
    }

    fn union(&mut self, left: usize, right: usize) {
        let left = self.find(left);
        let right = self.find(right);
        if left != right {
            self.parent[left] = right;
        }
    }

    fn push_node(&mut self) -> usize {
        let index = self.parent.len();
        self.parent.push(index);
        index
    }
}

/// Streaming components-and-metrics reduction over one graph scan.
///
/// Node positions follow arrival order while streaming; `finish`
/// remaps every array into ascending entity order before PageRank so
/// the floating-point summation order matches the assembled-scan
/// reduction exactly.
#[derive(Default)]
pub struct GraphMetricsAccumulator {
    nodes: Vec<EntityId>,
    positions: HashMap<EntityId, usize>,
    sets: DisjointSet,
    adjacency: Vec<Vec<usize>>,
    out_edges: Vec<Vec<usize>>,
    weighted_degree: Vec<f64>,
    degree_internal: Vec<usize>,
    degree_total: Vec<usize>,
}

impl GraphScanVisitor for GraphMetricsAccumulator {
    fn on_node(&mut self, id: EntityId, _children: &[EntityId]) {
        if self.positions.contains_key(&id) {
            return;
        }
        let index = self.sets.push_node();
        self.positions.insert(id, index);
        self.nodes.push(id);
        self.adjacency.push(Vec::new());
        self.out_edges.push(Vec::new());
        self.weighted_degree.push(0.0);
        self.degree_internal.push(0);
        self.degree_total.push(0);
    }

    fn on_edge(&mut self, edge: &ScannedEdge) {
        let Some(&caller) = self.positions.get(&edge.caller) else {
            return;
        };
        self.degree_total[caller] += 1;
        if !edge.is_external {
            self.degree_internal[caller] += 1;
        }
        let Some(callee_id) = edge.callee else {
            return;
        };
        let Some(&callee) = self.positions.get(&callee_id) else {
            return;
        };
        self.degree_total[callee] += 1;
        if !edge.is_external {
            self.degree_internal[callee] += 1;
        }
        if callee == caller {
            return;
        }
        self.sets.union(caller, callee);
        self.adjacency[caller].push(callee);
        self.adjacency[callee].push(caller);
        self.out_edges[caller].push(callee);
        let weight = f64::from(edge_load(&edge.relation_type, edge.call_frequency));
        self.weighted_degree[caller] += weight;
        self.weighted_degree[callee] += weight;
    }
}

impl GraphMetricsAccumulator {
    pub fn finish(mut self) -> (Vec<Vec<u64>>, Vec<AnalysisEntityMetrics>) {
        let node_count = self.nodes.len();
        if node_count == 0 {
            return (Vec::new(), Vec::new());
        }
        let mut groups: HashMap<usize, Vec<u64>> = HashMap::new();
        for (index, id) in self.nodes.iter().enumerate() {
            let root = self.sets.find(index);
            groups.entry(root).or_default().push(id.0);
        }
        let mut components: Vec<Vec<u64>> = groups.into_values().collect();
        for component in &mut components {
            component.sort_unstable();
        }
        components.sort_by(|left, right| {
            right
                .len()
                .cmp(&left.len())
                .then_with(|| left.first().cmp(&right.first()))
        });

        // Ascending entity order = the assembled scan's node order.
        let mut order: Vec<usize> = (0..node_count).collect();
        order.sort_by_key(|&index| self.nodes[index]);
        let mut remap = vec![0usize; node_count];
        for (new_index, &old_index) in order.iter().enumerate() {
            remap[old_index] = new_index;
        }
        let adjacency: Vec<Vec<usize>> = order
            .iter()
            .map(|&old| {
                self.adjacency[old]
                    .iter()
                    .map(|&target| remap[target])
                    .collect()
            })
            .collect();
        let out_edges: Vec<Vec<usize>> = order
            .iter()
            .map(|&old| {
                self.out_edges[old]
                    .iter()
                    .map(|&target| remap[target])
                    .collect()
            })
            .collect();
        let permute =
            |values: &[f64]| -> Vec<f64> { order.iter().map(|&old| values[old]).collect() };
        let permute_usize =
            |values: &[usize]| -> Vec<usize> { order.iter().map(|&old| values[old]).collect() };
        let weighted_degree = permute(&self.weighted_degree);
        let degree_internal = permute_usize(&self.degree_internal);
        let degree_total = permute_usize(&self.degree_total);

        let pagerank = compute_pagerank(&out_edges, node_count);
        let max_degree = node_count.saturating_sub(1) as f64;
        let mut metrics = Vec::with_capacity(node_count);
        for new_index in 0..node_count {
            let id = self.nodes[order[new_index]];
            let degree = adjacency[new_index].len() as f64;
            metrics.push(AnalysisEntityMetrics {
                entity_id: id.0,
                weighted_degree: weighted_degree[new_index],
                degree_centrality: if node_count <= 1 {
                    0.0
                } else {
                    degree / max_degree
                },
                pagerank: pagerank[new_index],
                degree_internal: degree_internal[new_index],
                degree_total: degree_total[new_index],
            });
        }
        (components, metrics)
    }
}

/// Streamed metrics for one snapshot under an explicit budget.
pub fn compute_metrics_streaming(
    index: &LayeredSnapshotIndex,
    limits: GraphScanLimits,
) -> Result<Vec<AnalysisEntityMetrics>, GraphScanError> {
    let mut accumulator = GraphMetricsAccumulator::default();
    index.scan_graph_visit(limits, &mut accumulator)?;
    Ok(accumulator.finish().1)
}

/// Compute per-entity metrics directly from an already assembled scan.
pub fn compute_metrics_from_scan(scan: &GraphScan) -> Vec<AnalysisEntityMetrics> {
    components_and_metrics(scan).1
}

fn components_and_metrics(scan: &GraphScan) -> (Vec<Vec<u64>>, Vec<AnalysisEntityMetrics>) {
    let mut accumulator = GraphMetricsAccumulator::default();
    for &id in &scan.nodes {
        accumulator.on_node(id, &[]);
    }
    for edge in &scan.edges {
        accumulator.on_edge(edge);
    }
    accumulator.finish()
}

/// PageRank over the directed caller -> callee edges.
///
/// Matches the historical `graph_metrics` iteration exactly: a node's rank
/// flows to each distinct target reached by its outgoing edges, with the
/// denominator counting parallel edges, and dangling nodes distribute their
/// rank uniformly.
fn compute_pagerank(out_edges: &[Vec<usize>], node_count: usize) -> Vec<f64> {
    const DAMPING: f64 = 0.85;
    const EPSILON: f64 = 1e-6;
    const MAX_ITER: usize = 100;

    let initial = 1.0 / node_count as f64;
    let mut ranks = vec![initial; node_count];
    let out_degree: Vec<usize> = out_edges.iter().map(Vec::len).collect();
    let mut predecessors: Vec<Vec<usize>> = vec![Vec::new(); node_count];
    for (source, targets) in out_edges.iter().enumerate() {
        for &target in targets {
            predecessors[target].push(source);
        }
    }
    for list in &mut predecessors {
        list.sort_unstable();
        list.dedup();
    }

    for _ in 0..MAX_ITER {
        let dangling: f64 = (0..node_count)
            .filter(|&node| out_degree[node] == 0)
            .map(|node| ranks[node])
            .sum();
        let base = (1.0 - DAMPING) / node_count as f64 + DAMPING * dangling / node_count as f64;
        let mut next = vec![base; node_count];
        for (target, sources) in predecessors.iter().enumerate() {
            let mut rank = base;
            for &source in sources {
                let out = out_degree[source];
                if out > 0 {
                    rank += DAMPING * ranks[source] / out as f64;
                }
            }
            next[target] = rank;
        }
        let max_diff = ranks
            .iter()
            .zip(&next)
            .map(|(current, updated)| (current - updated).abs())
            .fold(0.0_f64, f64::max);
        ranks = next;
        if max_diff < EPSILON {
            break;
        }
    }
    ranks
}

fn default_communities(scan: &GraphScan) -> Vec<AnalysisCommunity> {
    const INFERRED_SCALE: f32 = 0.5;
    let mut nodes: Vec<EntityId> = scan.nodes.clone();
    let mut member_set: HashSet<EntityId> = nodes.iter().copied().collect();
    let mut edges: Vec<(EntityId, EntityId, f32)> = Vec::new();
    for edge in &scan.edges {
        if !member_set.contains(&edge.caller) {
            continue;
        }
        let Some(callee) = edge.callee else {
            continue;
        };
        if callee == edge.caller {
            continue;
        }
        let mut weight = edge_load(&edge.relation_type, edge.call_frequency);
        weight *= edge.confidence_scale(INFERRED_SCALE);
        if !weight.is_finite() || weight <= 0.0 {
            continue;
        }
        if !member_set.contains(&callee) {
            member_set.insert(callee);
            nodes.push(callee);
        }
        edges.push((edge.caller, callee, weight));
    }
    let containment_weight = edge_load(&RelationType::Inheritance, 1);
    if containment_weight.is_finite() && containment_weight > 0.0 {
        for (parent, child) in &scan.containment {
            if member_set.contains(parent) && member_set.contains(child) {
                edges.push((*parent, *child, containment_weight));
            }
        }
    }
    nodes.sort();
    nodes.dedup();
    let options = CommunityOptions {
        resolution: 1.0,
        hub_percentile: None,
        max_community_fraction: 0.25,
        cohesion_threshold: 0.05,
    };
    detect_communities_detailed(&nodes, &edges, options)
        .into_iter()
        .map(|community| AnalysisCommunity {
            members: community.members.into_iter().map(|id| id.0).collect(),
            cohesion: community.cohesion,
            hub: community.hub.map(|id| id.0),
        })
        .collect()
}

fn entity_cycles_from_scan(scan: &GraphScan, max_cycles: usize) -> (Vec<Vec<u64>>, bool) {
    struct Frame {
        node: EntityId,
        successors: Vec<EntityId>,
        cursor: usize,
    }
    let node_set: HashSet<EntityId> = scan.nodes.iter().copied().collect();
    let mut successors: HashMap<EntityId, Vec<EntityId>> = HashMap::new();
    for edge in &scan.edges {
        let Some(callee) = edge.callee else {
            continue;
        };
        if !node_set.contains(&edge.caller) || !node_set.contains(&callee) {
            continue;
        }
        successors.entry(edge.caller).or_default().push(callee);
    }
    for list in successors.values_mut() {
        list.sort();
        list.dedup();
    }

    let mut cycles: Vec<Vec<EntityId>> = Vec::new();
    let mut done: HashSet<EntityId> = HashSet::new();
    for root in &scan.nodes {
        if done.contains(root) || cycles.len() >= max_cycles {
            continue;
        }
        let mut path: Vec<EntityId> = vec![*root];
        let mut on_path: HashSet<EntityId> = HashSet::from([*root]);
        let mut stack: Vec<Frame> = vec![Frame {
            node: *root,
            successors: successors.get(root).cloned().unwrap_or_default(),
            cursor: 0,
        }];
        while let Some(frame) = stack.last_mut() {
            if frame.cursor >= frame.successors.len() {
                let node = frame.node;
                stack.pop();
                on_path.remove(&node);
                done.insert(node);
                continue;
            }
            let next = frame.successors[frame.cursor];
            frame.cursor += 1;
            if done.contains(&next) {
                continue;
            }
            if on_path.contains(&next) {
                if let Some(start) = path.iter().position(|node| *node == next) {
                    cycles.push(path[start..].to_vec());
                    if cycles.len() >= max_cycles {
                        break;
                    }
                }
                continue;
            }
            on_path.insert(next);
            path.push(next);
            stack.push(Frame {
                node: next,
                successors: successors.get(&next).cloned().unwrap_or_default(),
                cursor: 0,
            });
        }
    }
    let truncated = cycles.len() >= max_cycles;
    let mut mapped: Vec<Vec<u64>> = cycles
        .into_iter()
        .map(|cycle| cycle.into_iter().map(|id| id.0).collect())
        .collect();
    mapped.sort_by(|left, right| left.len().cmp(&right.len()).then_with(|| left.cmp(right)));
    (mapped, truncated)
}

fn file_cycles_from_index(
    index: &LayeredSnapshotIndex,
    max_cycles: usize,
) -> (Vec<Vec<String>>, bool) {
    use crate::index::view::RelationIndexView;

    struct Frame {
        file: String,
        dependencies: Vec<String>,
        cursor: usize,
    }
    let mut cycles: Vec<Vec<String>> = Vec::new();
    let mut done: HashSet<String> = HashSet::new();
    let mut files = index.dependency_files();
    files.sort();

    for root in files {
        if done.contains(&root) || cycles.len() >= max_cycles {
            continue;
        }
        let mut path: Vec<String> = vec![root.clone()];
        let mut on_path: HashSet<String> = HashSet::from([root.clone()]);
        let mut stack: Vec<Frame> = vec![Frame {
            file: root.clone(),
            dependencies: index.dependencies_of(&root),
            cursor: 0,
        }];
        while let Some(frame) = stack.last_mut() {
            if frame.cursor >= frame.dependencies.len() {
                let file = frame.file.clone();
                stack.pop();
                on_path.remove(&file);
                done.insert(file);
                continue;
            }
            let next = frame.dependencies[frame.cursor].clone();
            frame.cursor += 1;
            if next == root && path.len() == 1 {
                continue;
            }
            if done.contains(&next) {
                continue;
            }
            if on_path.contains(&next) {
                if let Some(start) = path.iter().position(|file| *file == next) {
                    cycles.push(path[start..].to_vec());
                    if cycles.len() >= max_cycles {
                        break;
                    }
                }
                continue;
            }
            on_path.insert(next.clone());
            path.push(next.clone());
            stack.push(Frame {
                file: next.clone(),
                dependencies: index.dependencies_of(&next),
                cursor: 0,
            });
        }
    }
    let truncated = cycles.len() >= max_cycles;
    cycles.sort_by(|left, right| left.len().cmp(&right.len()).then_with(|| left.cmp(right)));
    (cycles, truncated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::EntityIndexOps;
    use crate::index::core::RelationIndex;
    use crate::index::snapshot_index::RelationSnapshotIndex;
    use cce_types::{Entity, EntityKind, Span};
    use std::collections::HashMap;
    use std::sync::Arc;

    fn entity(id: u64, name: &str) -> Entity {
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
            call_context: CallContext::Direct,
            overload_signature: None,
            call_frequency: 1,
            cfg_condition: None,
        }
    }

    fn snapshot_with_relations(
        entities: &[(u64, &str)],
        relations: &[(u64, u64)],
    ) -> LayeredSnapshotIndex {
        let mut index = RelationIndex::new();
        for (id, name) in entities {
            index.add_function_with_path(EntityId(*id), entity(*id, name), format!("{name}.rs"));
        }
        for (from, to) in relations {
            index.add_resolved_relation(relation(*from, *to));
        }
        LayeredSnapshotIndex::new(Arc::new(RelationSnapshotIndex::from_index_owned(
            &mut index,
        )))
    }

    #[test]
    fn analysis_snapshot_covers_components_metrics_and_cycles() {
        let view = snapshot_with_relations(
            &[(1, "a"), (2, "b"), (3, "c"), (4, "d")],
            &[(1, 2), (2, 1), (3, 4)],
        );
        let analysis = build_default_analysis_snapshot(&view);
        assert_eq!(analysis.components, vec![vec![1, 2], vec![3, 4]]);
        let metrics = analysis.metrics_of(1).expect("entity 1 metrics");
        assert!(metrics.degree_centrality > 0.0);
        assert!(metrics.pagerank > 0.0);
        assert_eq!(metrics.degree_internal, 2);
        assert_eq!(analysis.entity_cycles, vec![vec![1, 2]]);
        assert!(!analysis.communities.is_empty());
        assert!(!analysis.entity_cycles_truncated);
    }

    #[test]
    fn scan_budget_exhaustion_is_explicit() {
        let view = snapshot_with_relations(&[(1, "a"), (2, "b")], &[(1, 2)]);
        let limits = GraphScanLimits {
            max_shards: 64,
            max_nodes: 1,
            max_edges: 16,
        };
        let error = view.scan_graph(limits).expect_err("node budget exhausted");
        match error {
            GraphScanError::Budget(exceeded) => {
                assert_eq!(exceeded.resource, GraphScanResource::Nodes);
                assert_eq!(exceeded.limit, 1);
            }
            other => panic!("unexpected error: {other}"),
        }
        let limits = GraphScanLimits {
            max_shards: 64,
            max_nodes: 16,
            max_edges: 0,
        };
        let edge_error = view.scan_graph(limits).expect_err("edge budget exhausted");
        assert!(matches!(
            edge_error,
            GraphScanError::Budget(GraphScanBudgetExceeded {
                resource: GraphScanResource::Edges,
                ..
            })
        ));
    }

    #[test]
    fn analysis_cycle_candidate_set_is_bounded() {
        let view = snapshot_with_relations(&[(1, "a"), (2, "b")], &[(1, 2), (2, 1)]);
        let analysis = build_analysis_snapshot(&view, 1);
        assert_eq!(analysis.entity_cycles.len(), 1);
        assert!(analysis.entity_cycles_truncated);
    }

    fn empty_delta(epoch: i64) -> cce_types::SnapshotDelta {
        cce_types::SnapshotDelta {
            epoch,
            base_epoch: 0,
            config_fingerprint: "cfg".to_string(),
            removed_files: Vec::new(),
            added_files: Vec::new(),
            removed_entities: Vec::new(),
            added_entities: Vec::new(),
            removed_relations: Vec::new(),
            added_relations: Vec::new(),
            file_relation_diffs: Vec::new(),
            import_diffs: Vec::new(),
            export_diffs: Vec::new(),
            dependency_diffs: Vec::new(),
            relation_edges_dropped_unbounded: 0,
            renamed_entities: Vec::new(),
        }
    }

    #[test]
    fn layered_chain_over_threshold_is_rejected() {
        use crate::index::snapshot_index::LAYERED_CHAIN_COMPACTION_THRESHOLD;

        let view = snapshot_with_relations(&[(1, "a")], &[]);
        let rejecting: Vec<Arc<cce_types::SnapshotDelta>> = (0
            ..=LAYERED_CHAIN_COMPACTION_THRESHOLD as i64)
            .map(|epoch| Arc::new(empty_delta(epoch)))
            .collect();
        assert!(LayeredSnapshotIndex::with_deltas(Arc::clone(&view.base), rejecting).is_err());

        let allowed: Vec<Arc<cce_types::SnapshotDelta>> = (0..LAYERED_CHAIN_COMPACTION_THRESHOLD
            as i64)
            .map(|epoch| Arc::new(empty_delta(epoch)))
            .collect();
        let layered = LayeredSnapshotIndex::with_deltas(Arc::clone(&view.base), allowed)
            .expect("chain at the threshold is accepted");
        assert!(layered.should_compact());
    }

    #[test]
    fn delta_relations_are_merged_into_the_scan() {
        let view = snapshot_with_relations(&[(1, "a"), (2, "b")], &[]);
        let delta = Arc::new(cce_types::SnapshotDelta {
            epoch: 1,
            base_epoch: 0,
            config_fingerprint: "cfg".to_string(),
            removed_files: Vec::new(),
            added_files: Vec::new(),
            removed_entities: Vec::new(),
            added_entities: Vec::new(),
            removed_relations: Vec::new(),
            added_relations: vec![relation(1, 2)],
            file_relation_diffs: Vec::new(),
            import_diffs: Vec::new(),
            export_diffs: Vec::new(),
            dependency_diffs: Vec::new(),
            relation_edges_dropped_unbounded: 0,
            renamed_entities: Vec::new(),
        });
        let layered = LayeredSnapshotIndex::with_deltas(Arc::clone(&view.base), vec![delta])
            .expect("single delta is within the limit");
        let analysis = build_default_analysis_snapshot(&layered);
        assert_eq!(analysis.components, vec![vec![1, 2]]);
    }

    #[test]
    fn streaming_scan_matches_assembled_scan_through_deltas() {
        let view =
            snapshot_with_relations(&[(1, "a"), (2, "b"), (3, "c"), (4, "d")], &[(1, 2), (2, 3)]);
        let mut delta1 = empty_delta(1);
        delta1.removed_relations = vec![relation(1, 2)];
        delta1.added_relations = vec![relation(3, 4)];
        let mut delta2 = empty_delta(2);
        delta2.added_relations = vec![relation(1, 2)];
        let layered = LayeredSnapshotIndex::with_deltas(
            Arc::clone(&view.base),
            vec![Arc::new(delta1), Arc::new(delta2)],
        )
        .expect("two deltas are within the limit");

        let scan = layered.scan_graph_complete();
        assert_eq!(
            scan.edges.len(),
            3,
            "remove-then-re-add must keep exactly one (1, 2) edge"
        );
        let streamed = compute_metrics_streaming(
            &layered,
            GraphScanLimits {
                max_shards: 64,
                max_nodes: 100,
                max_edges: 100,
            },
        )
        .expect("streaming metrics within budget");
        assert_eq!(
            streamed,
            compute_metrics_from_scan(&scan),
            "streamed metrics must equal the assembled-scan reduction"
        );
        let entity1 = streamed
            .iter()
            .find(|metrics| metrics.entity_id == 1)
            .expect("entity 1 metrics");
        assert_eq!(entity1.degree_internal, 1);
    }
}
