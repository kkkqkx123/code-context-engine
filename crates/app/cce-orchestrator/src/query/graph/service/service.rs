//! Graph queries.

use super::builder::*;
use super::paginate::*;
use super::types::*;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use crate::query::error::{QueryError, Result};
use crate::query::relation_searcher::{PathQueryOptions, RelationSearcher};
use cce_codegraph::RelationQueryError;
use cce_codegraph::graph_analysis::{
    GraphScan, GraphScanError, GraphScanLimits, ScannedEdge, compute_metrics_from_scan,
};
use cce_codegraph::graph_metrics::EntityMetrics;
use cce_codegraph::index::snapshot_index::LayeredSnapshotIndex;
use cce_types::relation::edge_load;
use cce_types::{
    DetailedCommunity, EntityId, GraphCommunityOptions, GraphFilter, GraphPagination,
    PagedComponents, PagedDetailedCommunities, PagedSubGraph, RelationAnalysisSnapshot, SubGraph,
};

/// Whether a filter leaves the relation domain unrestricted.
fn has_domain_or_type_filter(filter: &GraphFilter) -> bool {
    !filter.relation_domains.is_empty() || !filter.relation_types.is_empty()
}

/// Whether a scanned edge survives a graph filter; mirrors
/// [`cce_types::relation::RelationGraphFilter::accepts_relation`].
fn accepts_scanned(filter: &GraphFilter, edge: &ScannedEdge) -> bool {
    if !filter.include_external && edge.is_external {
        return false;
    }
    if !filter.relation_domains.is_empty()
        && !filter
            .relation_domains
            .iter()
            .any(|domain| domain == edge.relation_type.domain())
    {
        return false;
    }
    if !filter.relation_types.is_empty() && !filter.relation_types.contains(&edge.relation_type) {
        return false;
    }
    true
}

/// Run a bounded graph scan, mapping budget exhaustion onto the explicit
/// budget error instead of degrading to a partial graph.
fn scan_graph(index: &LayeredSnapshotIndex) -> Result<GraphScan> {
    index
        .scan_graph(GraphScanLimits::for_snapshot(index))
        .map_err(|error| match error {
            GraphScanError::Budget(exceeded) => QueryError::BudgetExhausted {
                resource: exceeded.resource.as_str().to_string(),
                limit: exceeded.limit,
                required: exceeded.required,
            },
            GraphScanError::Storage(error) => QueryError::Storage(error.to_string()),
        })
}

fn is_default_community_options(options: &GraphCommunityOptions) -> bool {
    let default = GraphCommunityOptions::default();
    options.resolution == default.resolution
        && options.hub_percentile.is_none()
        && options.sanitized_inferred_scale() == default.sanitized_inferred_scale()
        && options.max_community_fraction == default.max_community_fraction
        && options.cohesion_threshold == default.cohesion_threshold
}

/// Nodes and weighted edges backing community detection for one filter.
type CommunityInputs = (Vec<EntityId>, Vec<(EntityId, EntityId, f32)>);

pub struct GraphService {
    pub(crate) searcher: Arc<RelationSearcher>,
}

impl GraphService {
    /// Wrap an existing relation searcher.
    pub fn new(searcher: Arc<RelationSearcher>) -> Self {
        Self { searcher }
    }

    /// Access the underlying searcher.
    pub fn searcher(&self) -> &RelationSearcher {
        &self.searcher
    }

    /// Ego neighborhood of one entity up to `depth` hops.
    pub fn ego_graph(
        &self,
        root: EntityId,
        depth: usize,
        direction: GraphDirection,
    ) -> Result<SubGraph> {
        let index = self.searcher.query().index();
        let mut builder = SubGraphBuilder::new(index);
        builder.insert_entity(root);

        let mut visited: HashSet<EntityId> = HashSet::from([root]);
        let mut frontier: VecDeque<(EntityId, usize)> = VecDeque::from([(root, 0)]);
        while let Some((current, hops)) = frontier.pop_front() {
            if hops >= depth || builder.len() >= MAX_GRAPH_NODES {
                continue;
            }
            for (neighbor, edge) in self.neighbors(current, direction) {
                builder.insert_edge(edge);
                if visited.insert(neighbor) {
                    builder.insert_entity(neighbor);
                    frontier.push_back((neighbor, hops + 1));
                }
            }
        }
        Ok(builder.finish())
    }

    /// Shortest path between two entities as a linear subgraph.
    ///
    /// A missing endpoint is reported as no path (`Ok(None)`) rather than an
    /// error, matching the graph contract where reachability is the question.
    /// Edges preserve the true relation type and call context from traversal.
    ///
    /// The filter constrains traversal itself, not just the returned edges:
    /// an edge the filter rejects is never crossed, so `domains=call` yields a
    /// call-only path rather than a path trimmed after the fact.
    pub fn shortest_path(
        &self,
        start: EntityId,
        end: EntityId,
        max_depth: usize,
    ) -> Result<Option<SubGraph>> {
        self.shortest_path_with_options(start, end, max_depth, &GraphFilter::allow_all())
    }

    /// Shortest path with relation filtering.
    pub fn shortest_path_with_options(
        &self,
        start: EntityId,
        end: EntityId,
        max_depth: usize,
        filter: &GraphFilter,
    ) -> Result<Option<SubGraph>> {
        let options = PathQueryOptions::new().with_max_depth(max_depth);
        let nodes = match self
            .searcher
            .find_path_filtered(start, end, &options, filter)
        {
            Ok(nodes) => nodes,
            Err(QueryError::Relation(RelationQueryError::NotFound(_))) => return Ok(None),
            Err(other) => return Err(other),
        };
        let Some(nodes) = nodes else { return Ok(None) };
        let index = self.searcher.query().index();
        let mut builder = SubGraphBuilder::new(index);
        let mut previous: Option<EntityId> = None;
        for node in &nodes {
            builder.insert_call_node(node);
            if let Some(prev) = previous {
                builder.insert_path_edge(prev, node);
            }
            previous = Some(node.function_id);
        }
        Ok(Some(builder.finish()))
    }

    /// Induced subgraph over an explicit entity set.
    pub fn subgraph(&self, ids: &[EntityId]) -> Result<SubGraph> {
        Ok(self
            .subgraph_with_options(ids, &GraphFilter::allow_all(), GraphPagination::default())?
            .into_subgraph())
    }

    /// Induced subgraph with relation filtering and pagination.
    pub fn subgraph_with_options(
        &self,
        ids: &[EntityId],
        filter: &GraphFilter,
        pagination: GraphPagination,
    ) -> Result<PagedSubGraph> {
        let index = self.searcher.query().index();
        let mut builder = SubGraphBuilder::new(index);
        let wanted: HashSet<EntityId> = ids.iter().copied().collect();
        for id in &wanted {
            builder.insert_entity(*id);
        }
        for id in &wanted {
            for relation in self.searcher.get_callees(*id) {
                if !filter.accepts_relation(&relation) {
                    continue;
                }
                if let Some(target) = relation.callee_id {
                    if wanted.contains(&target) {
                        builder.insert_relation(*id, &relation);
                    }
                } else if filter.include_external {
                    builder.insert_relation(*id, &relation);
                }
            }
        }
        Ok(paginate_graph(builder.finish(), pagination))
    }

    /// Connected components over internal edges (union-find).
    ///
    /// Unfiltered and uncapped; prefer [`Self::connected_components_with_options`]
    /// on projects large enough for the whole component list to matter.
    /// Members are stable symbol ids.
    pub fn connected_components(&self) -> Result<Vec<Vec<String>>> {
        Ok(self
            .connected_components_with_options(
                &GraphFilter::allow_all(),
                GraphPagination::default(),
            )?
            .components)
    }

    /// Connected components with relation filtering and pagination.
    ///
    /// Only edges accepted by the filter join two entities into the same
    /// component, so `domains=call` yields the call-graph decomposition rather
    /// than the same partition with cosmetic changes. An unrestricted filter
    /// projects from the published analysis snapshot; a filtered request runs
    /// the bounded streaming scan and fails fast when its budget is exhausted.
    pub fn connected_components_with_options(
        &self,
        filter: &GraphFilter,
        pagination: GraphPagination,
    ) -> Result<PagedComponents> {
        let index = self.searcher.query().index();
        if !has_domain_or_type_filter(filter)
            && let Some(analysis) = index.analysis_snapshot()
        {
            return Ok(project_components(&analysis, pagination, index));
        }
        let scan = scan_graph(index)?;
        components_from_scan(&scan, filter, pagination, index)
    }

    /// Community partition with relation filtering and pagination.
    ///
    /// Only edges accepted by the filter contribute weight, so `domains=call`
    /// yields the call-graph partition. Weak evidence counts half so inferred
    /// links cannot glue unrelated clusters together. Groups arrive largest
    /// first with a member-lexical tiebreak for stable ids. Uses default
    /// tuning knobs; use the detailed variant to adjust resolution or hub
    /// governance.
    pub fn communities_with_options(
        &self,
        filter: &GraphFilter,
        pagination: GraphPagination,
    ) -> Result<PagedComponents> {
        let detailed = self.communities_detailed_with_options(
            filter,
            pagination,
            GraphCommunityOptions::default(),
        )?;
        Ok(PagedComponents {
            components: detailed
                .communities
                .into_iter()
                .map(|community| community.members)
                .collect(),
            total_components: detailed.total_communities,
        })
    }

    /// Detailed community partition with tuning knobs.
    ///
    /// Shares edge construction with the plain variant and additionally
    /// reports cohesion and hub per group. Hub governance stays off unless
    /// the options enable it, keeping default exports stable. Inferred links
    /// are scaled by the configured multiplier so weak evidence cannot glue
    /// unrelated clusters together.
    pub fn communities_detailed_with_options(
        &self,
        filter: &GraphFilter,
        pagination: GraphPagination,
        options: GraphCommunityOptions,
    ) -> Result<PagedDetailedCommunities> {
        let index = self.searcher.query().index();
        if !has_domain_or_type_filter(filter)
            && is_default_community_options(&options)
            && let Some(analysis) = index.analysis_snapshot()
        {
            let total = analysis.communities.len();
            let communities: Vec<DetailedCommunity> = analysis
                .communities
                .iter()
                .skip(pagination.offset)
                .take(pagination.limit)
                .map(|community| {
                    let mut members: Vec<String> = community
                        .members
                        .iter()
                        .map(|id| node_id_of(index, EntityId(*id)))
                        .collect();
                    members.sort();
                    DetailedCommunity {
                        members,
                        cohesion: community.cohesion,
                        hub: community.hub.map(|id| node_id_of(index, EntityId(id))),
                    }
                })
                .collect();
            return Ok(PagedDetailedCommunities {
                communities,
                total_communities: total,
            });
        }
        let inferred_scale = options.sanitized_inferred_scale();
        let (nodes, edges) = self.community_inputs(filter, inferred_scale)?;
        let codegraph_options = cce_codegraph::communities::CommunityOptions {
            resolution: options.resolution,
            hub_percentile: options.hub_percentile,
            max_community_fraction: options.max_community_fraction,
            cohesion_threshold: options.cohesion_threshold,
        };
        let detailed = cce_codegraph::communities::detect_communities_detailed(
            &nodes,
            &edges,
            codegraph_options,
        );
        let total = detailed.len();
        let communities = detailed
            .into_iter()
            .skip(pagination.offset)
            .take(pagination.limit)
            .map(|community| {
                let mut members: Vec<String> = community
                    .members
                    .into_iter()
                    .map(|id| node_id_of(index, id))
                    .collect();
                members.sort();
                DetailedCommunity {
                    members,
                    cohesion: community.cohesion,
                    hub: community.hub.map(|id| node_id_of(index, id)),
                }
            })
            .collect();
        Ok(PagedDetailedCommunities {
            communities,
            total_communities: total,
        })
    }

    /// Edge list backing community detection for one filter.
    ///
    /// Centralizes node collection and weight construction so the plain and
    /// detailed partitions never diverge in input semantics. Nodes cover
    /// every indexed entity plus heterogeneous callees missing from the
    /// entity scan; containment edges glue types to their members when the
    /// filter allows structural relations. The scan is bounded: exceeding a
    /// budget surfaces as an explicit error instead of a truncated graph.
    pub(crate) fn community_inputs(
        &self,
        filter: &GraphFilter,
        inferred_scale: f32,
    ) -> Result<CommunityInputs> {
        let index = self.searcher.query().index();
        let scan = scan_graph(index)?;
        let mut nodes: Vec<EntityId> = scan.nodes.clone();
        let mut member_set: HashSet<EntityId> = nodes.iter().copied().collect();
        let mut edges: Vec<(EntityId, EntityId, f32)> = Vec::new();
        for edge in &scan.edges {
            if !member_set.contains(&edge.caller) {
                continue;
            }
            if !accepts_scanned(filter, edge) {
                continue;
            }
            let Some(callee) = edge.callee else {
                continue;
            };
            if callee == edge.caller {
                continue;
            }
            let mut weight = edge_load(&edge.relation_type, edge.call_frequency);
            weight *= edge.confidence_scale(inferred_scale);
            if !weight.is_finite() || weight <= 0.0 {
                continue;
            }
            if !member_set.contains(&callee) {
                member_set.insert(callee);
                nodes.push(callee);
            }
            edges.push((edge.caller, callee, weight));
        }
        let structural_allowed = (filter.relation_domains.is_empty()
            || filter
                .relation_domains
                .iter()
                .any(|domain| domain == "structural"))
            && (filter.relation_types.is_empty()
                || filter
                    .relation_types
                    .contains(&cce_types::RelationType::Inheritance));
        if structural_allowed {
            let containment_weight = edge_load(&cce_types::RelationType::Inheritance, 1);
            if containment_weight.is_finite() && containment_weight > 0.0 {
                for (parent, child) in &scan.containment {
                    if child == parent
                        || !member_set.contains(parent)
                        || !member_set.contains(child)
                    {
                        continue;
                    }
                    edges.push((*parent, *child, containment_weight));
                }
            }
        }
        nodes.sort();
        nodes.dedup();
        Ok((nodes, edges))
    }

    /// Community partition over internal edges, uncapped.
    /// Members are stable symbol ids.
    pub fn communities(&self) -> Result<Vec<Vec<String>>> {
        Ok(self
            .communities_with_options(&GraphFilter::allow_all(), GraphPagination::default())?
            .components)
    }

    /// Ego neighborhood with relation filtering and pagination.
    pub fn ego_graph_with_options(
        &self,
        root: EntityId,
        depth: usize,
        direction: GraphDirection,
        filter: &GraphFilter,
        pagination: GraphPagination,
    ) -> Result<PagedSubGraph> {
        let index = self.searcher.query().index();
        let mut builder = SubGraphBuilder::new(index);
        builder.insert_entity(root);

        let mut visited: HashSet<EntityId> = HashSet::from([root]);
        let mut frontier: VecDeque<(EntityId, usize)> = VecDeque::from([(root, 0)]);
        while let Some((current, hops)) = frontier.pop_front() {
            if hops >= depth || builder.len() >= MAX_GRAPH_NODES {
                continue;
            }
            for (neighbor, edge) in self.neighbors(current, direction) {
                let (_, relation) = &edge;
                if !filter.accepts_relation(relation) {
                    continue;
                }
                builder.insert_edge(edge);
                if visited.insert(neighbor) {
                    builder.insert_entity(neighbor);
                    frontier.push_back((neighbor, hops + 1));
                }
            }
        }
        Ok(paginate_graph(builder.finish(), pagination))
    }

    /// Full project export capped at `limit` nodes in entity order.
    pub fn export_full(&self, limit: usize) -> Result<SubGraph> {
        Ok(self
            .export_full_with_options(limit, &GraphFilter::allow_all(), GraphPagination::default())?
            .into_subgraph())
    }

    /// Full project export with hub-first ordering, filtering and pagination.
    ///
    /// Relations are filtered before ranking; each node's degree is the sum of
    /// accepted inbound and outbound edges. `limit` caps the selected hub set
    /// and `pagination` slices the induced subgraph afterwards. Totals reflect
    /// the selected hub set before pagination.
    pub fn export_full_with_options(
        &self,
        limit: usize,
        filter: &GraphFilter,
        pagination: GraphPagination,
    ) -> Result<PagedSubGraph> {
        let index = self.searcher.query().index();
        let degrees: HashMap<EntityId, usize> = if !has_domain_or_type_filter(filter)
            && let Some(analysis) = index.analysis_snapshot()
        {
            analysis
                .metrics
                .iter()
                .map(|metrics| {
                    (
                        EntityId(metrics.entity_id),
                        if filter.include_external {
                            metrics.degree_total
                        } else {
                            metrics.degree_internal
                        },
                    )
                })
                .collect()
        } else {
            let scan = scan_graph(index)?;
            let mut degrees: HashMap<EntityId, usize> =
                scan.nodes.iter().map(|id| (*id, 0)).collect();
            for edge in &scan.edges {
                if !accepts_scanned(filter, edge) {
                    continue;
                }
                if let Some(count) = degrees.get_mut(&edge.caller) {
                    *count += 1;
                }
                if let Some(callee) = edge.callee
                    && let Some(count) = degrees.get_mut(&callee)
                {
                    *count += 1;
                }
            }
            degrees
        };
        let mut ranked: Vec<(String, EntityId)> = degrees
            .keys()
            .map(|id| (node_id_of(index, *id), *id))
            .collect();
        ranked.sort_by(|left, right| {
            degrees
                .get(&right.1)
                .copied()
                .unwrap_or_default()
                .cmp(&degrees.get(&left.1).copied().unwrap_or_default())
                .then_with(|| left.0.cmp(&right.0))
        });
        let mut ids: Vec<EntityId> = ranked.into_iter().map(|(_, id)| id).collect();
        ids.truncate(limit);
        self.subgraph_with_options(&ids, filter, pagination)
    }

    /// Compute graph centrality metrics for all entities.
    ///
    /// Projects from the published analysis snapshot when available, otherwise
    /// runs the bounded streaming scan and reports budget exhaustion explicitly.
    pub fn compute_metrics(&self) -> Result<HashMap<EntityId, EntityMetrics>> {
        let index = self.searcher.query().index();
        let metrics = match index.analysis_snapshot() {
            Some(analysis) => analysis
                .metrics
                .iter()
                .map(|metrics| {
                    (
                        EntityId(metrics.entity_id),
                        EntityMetrics {
                            degree_centrality: metrics.degree_centrality,
                            pagerank: metrics.pagerank,
                        },
                    )
                })
                .collect(),
            None => {
                let scan = scan_graph(index)?;
                compute_metrics_from_scan(&scan)
                    .into_iter()
                    .map(|metrics| {
                        (
                            EntityId(metrics.entity_id),
                            EntityMetrics {
                                degree_centrality: metrics.degree_centrality,
                                pagerank: metrics.pagerank,
                            },
                        )
                    })
                    .collect()
            }
        };
        Ok(metrics)
    }
}

fn project_components(
    analysis: &RelationAnalysisSnapshot,
    pagination: GraphPagination,
    index: &LayeredSnapshotIndex,
) -> PagedComponents {
    let total = analysis.components.len();
    let components = analysis
        .components
        .iter()
        .skip(pagination.offset)
        .take(pagination.limit)
        .map(|component| {
            let mut ids: Vec<String> = component
                .iter()
                .map(|id| node_id_of(index, EntityId(*id)))
                .collect();
            ids.sort();
            ids
        })
        .collect();
    PagedComponents {
        components,
        total_components: total,
    }
}

fn components_from_scan(
    scan: &GraphScan,
    filter: &GraphFilter,
    pagination: GraphPagination,
    index: &LayeredSnapshotIndex,
) -> Result<PagedComponents> {
    let node_set: HashSet<EntityId> = scan.nodes.iter().copied().collect();
    let mut parent: HashMap<EntityId, EntityId> = scan.nodes.iter().map(|id| (*id, *id)).collect();
    fn find(parent: &mut HashMap<EntityId, EntityId>, mut node: EntityId) -> EntityId {
        while parent[&node] != node {
            let next = parent[&node];
            parent.insert(node, parent[&next]);
            node = next;
        }
        node
    }
    for edge in &scan.edges {
        if !accepts_scanned(filter, edge) {
            continue;
        }
        let Some(callee) = edge.callee else {
            continue;
        };
        if !node_set.contains(&edge.caller) || !node_set.contains(&callee) {
            continue;
        }
        let left = find(&mut parent, edge.caller);
        let right = find(&mut parent, callee);
        if left != right {
            parent.insert(left, right);
        }
    }
    let mut groups: HashMap<EntityId, Vec<EntityId>> = HashMap::new();
    let members: Vec<EntityId> = parent.keys().copied().collect();
    for member in members {
        let root = find(&mut parent, member);
        groups.entry(root).or_default().push(member);
    }
    let mut components: Vec<Vec<String>> = groups
        .into_values()
        .map(|group| {
            let mut ids: Vec<String> = group.into_iter().map(|id| node_id_of(index, id)).collect();
            ids.sort();
            ids
        })
        .collect();
    // Largest first so a truncated page keeps the structurally significant
    // components; ties break on the smallest member for determinism.
    components.sort_by(|left, right| {
        right
            .len()
            .cmp(&left.len())
            .then_with(|| left.first().cmp(&right.first()))
    });
    let total = components.len();
    let components = components
        .into_iter()
        .skip(pagination.offset)
        .take(pagination.limit)
        .collect();
    Ok(PagedComponents {
        components,
        total_components: total,
    })
}
