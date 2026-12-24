//! Graph queries.

use super::builder::*;
use super::paginate::*;
use super::types::*;
use super::weights::*;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use cce_codegraph::RelationQueryError;
use cce_codegraph::index::RelationIndexView;
use cce_types::EntityId;

use super::super::model::{
    DetailedCommunity, GraphCommunityOptions, GraphFilter, GraphPagination, PagedComponents,
    PagedDetailedCommunities, PagedSubGraph, SubGraph, confidence_of,
};
use crate::query::error::{QueryError, Result};
use crate::query::relation_searcher::{PathQueryOptions, RelationSearcher};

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
    pub fn connected_components(&self) -> Result<Vec<Vec<EntityId>>> {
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
    /// than the same partition with cosmetic changes.
    pub fn connected_components_with_options(
        &self,
        filter: &GraphFilter,
        pagination: GraphPagination,
    ) -> Result<PagedComponents> {
        let index = self.searcher.query().index();
        let mut parent: HashMap<EntityId, EntityId> = HashMap::new();
        index.for_each_function(|id, _| {
            parent.insert(id, id);
        });
        pub(crate) fn find(
            parent: &mut HashMap<EntityId, EntityId>,
            mut node: EntityId,
        ) -> EntityId {
            while parent[&node] != node {
                let next = parent[&node];
                parent.insert(node, parent[&next]);
                node = next;
            }
            node
        }
        index.for_each_resolved_relation(|caller, relations| {
            for relation in relations {
                if !filter.accepts_relation(relation) {
                    continue;
                }
                if let Some(callee) = relation.callee_id
                    && parent.contains_key(&caller)
                    && parent.contains_key(&callee)
                {
                    let a = find(&mut parent, caller);
                    let b = find(&mut parent, callee);
                    if a != b {
                        parent.insert(a, b);
                    }
                }
            }
        });
        let mut groups: HashMap<EntityId, Vec<EntityId>> = HashMap::new();
        let members: Vec<EntityId> = parent.keys().copied().collect();
        for member in members {
            let root = find(&mut parent, member);
            groups.entry(root).or_default().push(member);
        }
        let mut components: Vec<Vec<EntityId>> = groups.into_values().collect();
        for component in &mut components {
            component.sort();
        }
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
        let inferred_scale = options.sanitized_inferred_scale();
        let (nodes, edges) = self.community_inputs(filter, inferred_scale);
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
            .map(|community| DetailedCommunity {
                members: community.members,
                cohesion: community.cohesion,
                hub: community.hub,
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
    /// filter allows structural relations.
    pub(crate) fn community_inputs(
        &self,
        filter: &GraphFilter,
        inferred_scale: f32,
    ) -> (Vec<EntityId>, Vec<(EntityId, EntityId, f32)>) {
        let index = self.searcher.query().index();
        let mut nodes: Vec<EntityId> = Vec::new();
        index.for_each_function(|id, _| {
            nodes.push(id);
        });
        nodes.sort();
        let mut member_set: HashSet<EntityId> = nodes.iter().copied().collect();
        let mut edges: Vec<(EntityId, EntityId, f32)> = Vec::new();
        index.for_each_resolved_relation(|caller, relations| {
            if !member_set.contains(&caller) {
                return;
            }
            for relation in relations {
                if !filter.accepts_relation(relation) {
                    continue;
                }
                let Some(callee) = relation.callee_id else {
                    continue;
                };
                if callee == caller {
                    continue;
                }
                let mut weight = edge_load(&relation.relation_type, relation.call_frequency);
                weight *= options_scale(confidence_of(relation), inferred_scale);
                if !weight.is_finite() || weight <= 0.0 {
                    continue;
                }
                if !member_set.contains(&callee) {
                    member_set.insert(callee);
                    nodes.push(callee);
                }
                edges.push((caller, callee, weight));
            }
        });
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
                index.for_each_function(|id, entity| {
                    for child in &entity.children {
                        if *child == id || !member_set.contains(&id) || !member_set.contains(child)
                        {
                            continue;
                        }
                        edges.push((id, *child, containment_weight));
                    }
                });
            }
        }
        nodes.sort();
        nodes.dedup();
        (nodes, edges)
    }

    /// Community partition over internal edges, uncapped.
    pub fn communities(&self) -> Result<Vec<Vec<EntityId>>> {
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
        let mut degrees: HashMap<EntityId, usize> = HashMap::new();
        index.for_each_function(|id, _| {
            degrees.insert(id, 0);
        });
        index.for_each_resolved_relation(|caller, relations| {
            for relation in relations {
                if !filter.accepts_relation(relation) {
                    continue;
                }
                if let Some(count) = degrees.get_mut(&caller) {
                    *count += 1;
                }
                if let Some(callee) = relation.callee_id
                    && let Some(count) = degrees.get_mut(&callee)
                {
                    *count += 1;
                }
            }
        });
        let mut ids: Vec<EntityId> = degrees.keys().copied().collect();
        ids.sort_by(|left, right| {
            degrees
                .get(right)
                .copied()
                .unwrap_or_default()
                .cmp(&degrees.get(left).copied().unwrap_or_default())
                .then_with(|| left.cmp(right))
        });
        ids.truncate(limit);
        self.subgraph_with_options(&ids, filter, pagination)
    }

    /// Compute graph centrality metrics for all entities.
    pub fn compute_metrics(
        &self,
    ) -> std::collections::HashMap<cce_types::EntityId, cce_codegraph::graph_metrics::EntityMetrics>
    {
        cce_codegraph::graph_metrics::compute_metrics(self.searcher.query().index())
    }
}
