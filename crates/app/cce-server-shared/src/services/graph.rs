//! Graph query service shared by the HTTP and MCP surfaces.
//!
//! The service reuses the relation searcher's graph layer for traversal and
//! materialization, then describes every result with stable ids so transports
//! never touch the runtime entity numbering. Input validation that guards
//! project-wide scans lives here as well, keeping both surfaces on the same
//! bounds.

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};

use cce_codegraph::index::snapshot_query::{SnapshotEntityQueryOps, SnapshotSymbolQueryOps};
use cce_contract::ContractGraph;
use cce_orchestrator::query::{
    GraphCommunityOptions, GraphDirection, GraphFilter, GraphPagination, GraphService,
    StructuralDirection, StructuralKind,
};
use cce_types::{
    Confidence, EdgeKind, EntityId, EntityKind, Evidence, GraphEdge, GraphNode, NodeId, NodeKind,
    StableSymbolKey, UnresolvedReference,
};

use crate::context::SharedContext;

use super::relation::{
    RelationServiceError, RelationStamp, entity_ref, relation_access, relation_config,
    resolve_seed_in, stable_id, validate_relation_domains, validate_relation_types,
};

/// Maximum number of seeds accepted by an explicit subgraph request.
pub const MAX_SUBGRAPH_IDS: usize = 200;
/// Maximum component page size.
pub const MAX_COMPONENTS: usize = 5_000;
/// Maximum node budget of a full export.
pub const MAX_EXPORT_NODES: usize = 10_000;
/// Maximum entity-impact traversal depth.
pub const MAX_ENTITY_IMPACT_DEPTH: usize = 50;
/// Maximum cycle page size.
pub const MAX_CYCLES: usize = 5_000;
/// Maximum structural relation page size.
pub const MAX_STRUCTURAL: usize = 2_000;
/// Maximum module edges reported per file relation.
pub const MAX_MODULE_EDGES: usize = 5_000;
/// Maximum nodes merged into one cross-graph trace answer.
pub const MAX_TRACE_NODES: usize = 10_000;
/// Maximum contract reachability depth accepted by a trace query.
pub const MAX_TRACE_DEPTH: usize = 10;

/// Relation filter described without transport types.
#[derive(Debug, Clone, Default)]
pub struct GraphFilterSpec {
    /// Keep only relations in these coarse domains. Empty means no filtering.
    pub domains: Vec<String>,
    /// Keep only relations whose exact type is in this set.
    pub relation_types: Vec<String>,
    /// Whether to keep edges pointing outside the indexed project.
    pub include_external: bool,
}

impl GraphFilterSpec {
    fn to_filter(&self) -> Result<GraphFilter, RelationServiceError> {
        validate_relation_domains(&self.domains)?;
        Ok(GraphFilter {
            relation_domains: self.domains.clone(),
            relation_types: validate_relation_types(&self.relation_types)?,
            include_external: self.include_external,
        })
    }
}

/// Node pagination described without transport types.
#[derive(Debug, Clone, Copy)]
pub struct GraphPageSpec {
    pub offset: usize,
    pub limit: usize,
}

impl GraphPageSpec {
    fn to_pagination(self) -> GraphPagination {
        GraphPagination {
            offset: self.offset,
            limit: self.limit,
        }
    }
}

/// Traversal direction accepted on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphDirectionSpec {
    Forward,
    Backward,
    Both,
}

impl GraphDirectionSpec {
    /// Parse a canonical wire direction label (`in`, `out`, or `both`), case-insensitively.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "in" => Some(Self::Backward),
            "out" => Some(Self::Forward),
            "both" => Some(Self::Both),
            _ => None,
        }
    }

    /// Canonical wire label for this direction.
    pub fn label(self) -> &'static str {
        match self {
            Self::Forward => "out",
            Self::Backward => "in",
            Self::Both => "both",
        }
    }

    fn into_direction(self) -> GraphDirection {
        match self {
            Self::Forward => GraphDirection::Forward,
            Self::Backward => GraphDirection::Backward,
            Self::Both => GraphDirection::Both,
        }
    }
}

/// Scope of an entity-impact analysis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImpactScope {
    /// Follow entity-level relation edges.
    Entity,
    /// Follow the file-level dependency graph.
    File,
}

impl ImpactScope {
    /// Parse an impact scope label, case-insensitively.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.to_ascii_lowercase().as_str() {
            "entity" => Some(Self::Entity),
            "file" => Some(Self::File),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Entity => "entity",
            Self::File => "file",
        }
    }
}

/// Materialized graph page with totals before pagination.
#[derive(Debug, Clone)]
pub struct GraphView {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    pub total_nodes: usize,
    pub total_edges: usize,
    pub stamp: RelationStamp,
}

impl GraphView {
    /// Whether pagination dropped any node.
    ///
    /// Edges are induced on the returned node page and are never paginated
    /// independently, so a smaller edge list never means truncation.
    pub fn truncated(&self) -> bool {
        self.total_nodes > self.nodes.len()
    }
}

/// A shortest path answer; a missing path is not an error.
#[derive(Debug, Clone)]
pub struct GraphPath {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    pub found: bool,
    pub stamp: RelationStamp,
}

/// Connected components described by stable symbol ids.
#[derive(Debug, Clone)]
pub struct ComponentGroups {
    pub components: Vec<Vec<String>>,
    pub total_components: usize,
    pub stamp: RelationStamp,
}

/// One community described by stable symbol ids.
#[derive(Debug, Clone)]
pub struct CommunityView {
    /// Stable ids of members in ascending order.
    pub members: Vec<String>,
    /// Intra-community edge density in `0.0..=1.0`.
    pub cohesion: f64,
    /// Stable id of the hub member, when known.
    pub hub: Option<String>,
}

/// Detailed community partition with totals before pagination.
#[derive(Debug, Clone)]
pub struct CommunityGroups {
    pub communities: Vec<CommunityView>,
    pub total_communities: usize,
    pub stamp: RelationStamp,
}

/// Tuning knobs for community detection described without transport types.
#[derive(Debug, Clone, Copy, Default)]
pub struct CommunityOptionsSpec {
    /// Modularity resolution; larger values yield more communities.
    pub resolution: f64,
    /// Optional hub-exclusion percentile in `0.0..100.0`.
    pub hub_percentile: Option<f64>,
}

impl CommunityOptionsSpec {
    fn to_options(self) -> GraphCommunityOptions {
        GraphCommunityOptions {
            resolution: self.resolution,
            hub_percentile: self.hub_percentile,
            ..GraphCommunityOptions::default()
        }
    }
}

/// Dependency cycles described by stable symbol ids or project paths.
#[derive(Debug, Clone)]
pub struct CycleReport {
    pub cycles: Vec<Vec<String>>,
    pub returned_cycles: usize,
    pub truncated: bool,
    pub stamp: RelationStamp,
}

/// Impact of a file or entity change.
#[derive(Debug, Clone)]
pub struct ImpactView {
    pub changed: String,
    pub direct_dependents: Vec<String>,
    pub indirect_dependents: Vec<String>,
    pub impact_score: f64,
    pub stamp: RelationStamp,
}

/// One structural relation endpoint.
#[derive(Debug, Clone)]
pub struct StructuralEdgeView {
    pub entity_id: String,
    pub label: String,
    pub relation: String,
    pub domain: String,
    pub source_file: String,
}

/// Structural relations of one entity with the pre-pagination total.
#[derive(Debug, Clone)]
pub struct StructuralView {
    pub relations: Vec<StructuralEdgeView>,
    pub total_relations: usize,
    pub truncated: bool,
    pub stamp: RelationStamp,
}

/// One module-level import relation.
#[derive(Debug, Clone)]
pub struct ModuleEdgeView {
    pub entity_id: String,
    pub target: String,
    pub relation: String,
    pub domain: String,
}

/// Module relations of one file.
#[derive(Debug, Clone)]
pub struct ModuleView {
    pub file: String,
    pub imports: Vec<ModuleEdgeView>,
    pub exports: Vec<String>,
    pub caller_files: Vec<String>,
    pub stamp: RelationStamp,
}

/// Wire source location (`L<line>`) of one domain node span.
fn source_location(node: &GraphNode) -> String {
    match node.span {
        Some(span) if span.start_position.row != usize::MAX => {
            format!("L{}", span.start_position.row + 1)
        }
        _ => String::new(),
    }
}

/// Map service graph nodes/edges onto validated wire DTOs shared by HTTP and MCP.
///
/// The domain node kind stays internal (`symbol` with the entity kind as
/// subtype, `external`, contract kinds); the wire kind is the subtype when
/// present so symbol nodes keep their entity-kind label, and the node kind
/// otherwise. Contract edges carry no relation type, so their wire relation
/// and domain come from the edge kind.
pub fn to_wire_graph(
    nodes: Vec<GraphNode>,
    edges: Vec<GraphEdge>,
) -> Result<
    (
        Vec<cce_api::models::GraphNode>,
        Vec<cce_api::models::GraphEdge>,
    ),
    String,
> {
    let nodes = nodes
        .into_iter()
        .map(|node| cce_api::models::GraphNode {
            id: node.id.0.clone(),
            label: node.name.clone(),
            kind: node.subtype.clone().unwrap_or_else(|| node.kind.0.clone()),
            source_file: node.file.clone().unwrap_or_default(),
            source_location: source_location(&node),
            scoped_name: node.scoped_name.clone(),
            signature: node.signature.clone(),
        })
        .collect::<Vec<_>>();
    let edges = edges
        .into_iter()
        .map(|edge| cce_api::models::GraphEdge {
            source: edge.from.0.clone(),
            target: edge.to.0.clone(),
            relation: edge.query_relation(),
            domain: edge.query_domain(),
            confidence: edge.confidence.to_string(),
            call_context: edge.call_context.clone(),
            is_external: edge.is_external,
            weight: edge.weight,
            cfg_condition: edge.cfg_condition.clone(),
            callsite: edge.callsite.clone(),
            edge_id: if edge.edge_id.is_empty() {
                cce_types::edge_id_with_callsite(
                    edge.from.as_str(),
                    edge.to.as_str(),
                    &edge.query_relation(),
                    edge.callsite.as_deref(),
                )
            } else {
                edge.edge_id.clone()
            },
        })
        .collect::<Vec<_>>();
    for node in &nodes {
        node.validate().map_err(|msg| msg.to_string())?;
    }
    for edge in &edges {
        edge.validate().map_err(|msg| msg.to_string())?;
    }
    Ok((nodes, edges))
}

fn map_graph_query_error(error: cce_orchestrator::query::QueryError) -> RelationServiceError {
    match error {
        cce_orchestrator::query::QueryError::BudgetExhausted {
            resource,
            limit,
            required,
        } => RelationServiceError::BudgetExhausted {
            resource,
            limit,
            required,
        },
        other => RelationServiceError::Execution(other.to_string()),
    }
}

fn validate_page_limit(page: GraphPageSpec) -> Result<(), RelationServiceError> {
    if page.limit == 0 {
        return Err(RelationServiceError::InvalidInput(
            "limit must be at least 1".to_string(),
        ));
    }
    Ok(())
}

/// Ego neighborhood of one entity.
pub async fn ego(
    state: &SharedContext,
    project_id: i64,
    seed: &str,
    depth: usize,
    direction: GraphDirectionSpec,
    filter: &GraphFilterSpec,
    page: GraphPageSpec,
) -> Result<GraphView, RelationServiceError> {
    let filter = filter.to_filter()?;
    if depth == 0 {
        return Err(RelationServiceError::InvalidInput(
            "depth must be at least 1".to_string(),
        ));
    }
    validate_page_limit(page)?;
    let access = relation_access(state, project_id).await?;
    let max_depth = relation_config(state, project_id).await?.max_call_depth;
    let entity_id = resolve_seed_in(&access.snapshot, seed)?;
    let stamp = access.stamp().await;
    let paged = GraphService::new(access.searcher)
        .ego_graph_with_options(
            entity_id,
            depth.min(max_depth),
            direction.into_direction(),
            &filter,
            page.to_pagination(),
        )
        .map_err(map_graph_query_error)?;
    Ok(GraphView {
        total_nodes: paged.total_nodes,
        total_edges: paged.total_edges,
        nodes: paged.nodes,
        edges: paged.edges,
        stamp,
    })
}

/// Shortest path between two entities.
pub async fn path(
    state: &SharedContext,
    project_id: i64,
    start_seed: &str,
    end_seed: &str,
    max_depth: usize,
    filter: &GraphFilterSpec,
) -> Result<GraphPath, RelationServiceError> {
    let filter = filter.to_filter()?;
    if max_depth == 0 {
        return Err(RelationServiceError::InvalidInput(
            "max_depth must be at least 1".to_string(),
        ));
    }
    let access = relation_access(state, project_id).await?;
    let limit = relation_config(state, project_id).await?.max_call_depth;
    let start = resolve_seed_in(&access.snapshot, start_seed)?;
    let end = resolve_seed_in(&access.snapshot, end_seed)?;
    let stamp = access.stamp().await;
    let path = GraphService::new(access.searcher)
        .shortest_path_with_options(start, end, max_depth.min(limit), &filter)
        .map_err(map_graph_query_error)?;
    let (found, nodes, edges) = match path {
        Some(graph) => (true, graph.nodes, graph.edges),
        None => (false, Vec::new(), Vec::new()),
    };
    Ok(GraphPath {
        found,
        nodes,
        edges,
        stamp,
    })
}

/// Induced subgraph over an explicit seed set.
pub async fn subgraph(
    state: &SharedContext,
    project_id: i64,
    seeds: &[String],
    filter: &GraphFilterSpec,
    page: GraphPageSpec,
) -> Result<GraphView, RelationServiceError> {
    let filter = filter.to_filter()?;
    validate_page_limit(page)?;
    if seeds.is_empty() || seeds.len() > MAX_SUBGRAPH_IDS {
        return Err(RelationServiceError::InvalidInput(format!(
            "ids must list 1-{MAX_SUBGRAPH_IDS} stable symbol IDs"
        )));
    }
    let access = relation_access(state, project_id).await?;
    let entity_ids = seeds
        .iter()
        .map(|seed| resolve_seed_in(&access.snapshot, seed))
        .collect::<Result<Vec<_>, _>>()?;
    let stamp = access.stamp().await;
    let paged = GraphService::new(access.searcher)
        .subgraph_with_options(&entity_ids, &filter, page.to_pagination())
        .map_err(map_graph_query_error)?;
    Ok(GraphView {
        total_nodes: paged.total_nodes,
        total_edges: paged.total_edges,
        nodes: paged.nodes,
        edges: paged.edges,
        stamp,
    })
}

/// Connected components of the filtered graph.
pub async fn components(
    state: &SharedContext,
    project_id: i64,
    filter: &GraphFilterSpec,
    page: GraphPageSpec,
) -> Result<ComponentGroups, RelationServiceError> {
    let filter = filter.to_filter()?;
    if page.limit == 0 || page.limit > MAX_COMPONENTS {
        return Err(RelationServiceError::InvalidInput(format!(
            "limit must be within 1-{MAX_COMPONENTS}"
        )));
    }
    let access = relation_access(state, project_id).await?;
    let stamp = access.stamp().await;
    let paged = GraphService::new(access.searcher)
        .connected_components_with_options(&filter, page.to_pagination())
        .map_err(map_graph_query_error)?;
    Ok(ComponentGroups {
        components: paged.components,
        total_components: paged.total_components,
        stamp,
    })
}

/// Detailed community partition of the filtered graph.
///
/// Only edges accepted by the filter contribute weight. Groups arrive
/// largest first with cohesion and hub metadata for stable presentation.
/// Hub governance stays off unless the options enable it.
pub async fn communities(
    state: &SharedContext,
    project_id: i64,
    filter: &GraphFilterSpec,
    page: GraphPageSpec,
    options: CommunityOptionsSpec,
) -> Result<CommunityGroups, RelationServiceError> {
    let filter = filter.to_filter()?;
    if !options.resolution.is_finite() || options.resolution <= 0.0 {
        return Err(RelationServiceError::InvalidInput(
            "resolution must be finite and positive".to_string(),
        ));
    }
    if let Some(hub_percentile) = options.hub_percentile
        && (!hub_percentile.is_finite() || !(0.0..100.0).contains(&hub_percentile))
    {
        return Err(RelationServiceError::InvalidInput(
            "hub_percentile must be finite and in [0, 100)".to_string(),
        ));
    }
    if page.limit == 0 || page.limit > MAX_COMPONENTS {
        return Err(RelationServiceError::InvalidInput(format!(
            "limit must be within 1-{MAX_COMPONENTS}"
        )));
    }
    let access = relation_access(state, project_id).await?;
    let stamp = access.stamp().await;
    let paged = GraphService::new(access.searcher)
        .communities_detailed_with_options(&filter, page.to_pagination(), options.to_options())
        .map_err(map_graph_query_error)?;
    let communities = paged
        .communities
        .into_iter()
        .map(|community| CommunityView {
            members: community.members,
            cohesion: community.cohesion,
            hub: community.hub,
        })
        .collect();
    Ok(CommunityGroups {
        communities,
        total_communities: paged.total_communities,
        stamp,
    })
}

/// Full project export, hub-first and capped at `limit` nodes.
pub async fn export(
    state: &SharedContext,
    project_id: i64,
    limit: usize,
    filter: &GraphFilterSpec,
    page: GraphPageSpec,
) -> Result<GraphView, RelationServiceError> {
    let filter = filter.to_filter()?;
    if limit == 0 || limit > MAX_EXPORT_NODES {
        return Err(RelationServiceError::InvalidInput(format!(
            "limit must be within 1-{MAX_EXPORT_NODES}"
        )));
    }
    let access = relation_access(state, project_id).await?;
    let stamp = access.stamp().await;
    let paged = GraphService::new(access.searcher)
        .export_full_with_options(limit, &filter, page.to_pagination())
        .map_err(map_graph_query_error)?;
    Ok(GraphView {
        total_nodes: paged.total_nodes,
        total_edges: paged.total_edges,
        nodes: paged.nodes,
        edges: paged.edges,
        stamp,
    })
}

/// Impact of changing one file.
pub async fn file_impact(
    state: &SharedContext,
    project_id: i64,
    file: &str,
) -> Result<ImpactView, RelationServiceError> {
    if file.trim().is_empty() {
        return Err(RelationServiceError::InvalidInput(
            "file must not be empty".to_string(),
        ));
    }
    let access = relation_access(state, project_id).await?;
    let impact = access.searcher.get_change_impact(file);
    Ok(ImpactView {
        changed: impact.changed,
        direct_dependents: impact.direct_dependents,
        indirect_dependents: impact.indirect_dependents,
        impact_score: impact.impact_score,
        stamp: access.stamp().await,
    })
}

/// Impact of changing one entity.
pub async fn entity_impact(
    state: &SharedContext,
    project_id: i64,
    seed: &str,
    max_depth: usize,
    scope: ImpactScope,
) -> Result<ImpactView, RelationServiceError> {
    if max_depth == 0 || max_depth > MAX_ENTITY_IMPACT_DEPTH {
        return Err(RelationServiceError::InvalidInput(format!(
            "max_depth must be within 1-{MAX_ENTITY_IMPACT_DEPTH}"
        )));
    }
    let access = relation_access(state, project_id).await?;
    let entity_id = resolve_seed_in(&access.snapshot, seed)?;
    let impact = access
        .searcher
        .get_entity_impact(entity_id, max_depth, scope.as_str());
    Ok(ImpactView {
        changed: entity_ref(&access.snapshot, entity_id).stable_id,
        direct_dependents: impact.direct_dependents,
        indirect_dependents: impact.indirect_dependents,
        impact_score: impact.impact_score,
        stamp: access.stamp().await,
    })
}

/// Dependency cycles at entity or file level.
///
/// `level` is the canonical label already validated by the transport.
pub async fn cycles(
    state: &SharedContext,
    project_id: i64,
    file_level: bool,
    limit: usize,
) -> Result<CycleReport, RelationServiceError> {
    if limit == 0 || limit > MAX_CYCLES {
        return Err(RelationServiceError::InvalidInput(format!(
            "limit must be within 1-{MAX_CYCLES}"
        )));
    }
    let access = relation_access(state, project_id).await?;
    if let Some(analysis) = access.snapshot.analysis.as_ref() {
        if file_level {
            let total = analysis.file_cycles.len();
            let truncated = total > limit || analysis.file_cycles_truncated;
            let cycles: Vec<Vec<String>> =
                analysis.file_cycles.iter().take(limit).cloned().collect();
            let returned_cycles = cycles.len();
            return Ok(CycleReport {
                cycles,
                returned_cycles,
                truncated,
                stamp: access.stamp().await,
            });
        }
        let total = analysis.entity_cycles.len();
        let truncated = total > limit || analysis.entity_cycles_truncated;
        let cycles: Vec<Vec<String>> = analysis
            .entity_cycles
            .iter()
            .take(limit)
            .map(|cycle| {
                cycle
                    .iter()
                    .map(|id| {
                        let entity_id = cce_types::EntityId(*id);
                        stable_id(access.snapshot.index.as_ref(), entity_id)
                            .unwrap_or_else(|| format!("entity:{}", id))
                    })
                    .collect()
            })
            .collect();
        let returned_cycles = cycles.len();
        return Ok(CycleReport {
            cycles,
            returned_cycles,
            truncated,
            stamp: access.stamp().await,
        });
    }
    // Ask for one more than requested so `truncated` reflects reality instead
    // of assuming the page happened to be the last one.
    let probe = limit + 1;
    let mut cycles = if file_level {
        access
            .searcher
            .find_file_cycles(probe)
            .into_iter()
            .collect::<Vec<_>>()
    } else {
        access
            .searcher
            .find_entity_cycles(probe)
            .into_iter()
            .map(|members| {
                members
                    .into_iter()
                    .map(|id| {
                        stable_id(access.snapshot.index.as_ref(), id)
                            .unwrap_or_else(|| format!("entity:{}", id.0))
                    })
                    .collect()
            })
            .collect::<Vec<_>>()
    };
    let truncated = cycles.len() > limit;
    cycles.truncate(limit);
    let returned_cycles = cycles.len();
    Ok(CycleReport {
        cycles,
        returned_cycles,
        truncated,
        stamp: access.stamp().await,
    })
}

/// Typed structural relations of one entity.
pub async fn structural(
    state: &SharedContext,
    project_id: i64,
    seed: &str,
    kind: StructuralKind,
    direction: StructuralDirection,
    limit: usize,
) -> Result<StructuralView, RelationServiceError> {
    if limit == 0 || limit > MAX_STRUCTURAL {
        return Err(RelationServiceError::InvalidInput(format!(
            "limit must be within 1-{MAX_STRUCTURAL}"
        )));
    }
    let access = relation_access(state, project_id).await?;
    let entity_id = resolve_seed_in(&access.snapshot, seed)?;
    let resolved = access
        .searcher
        .structural_relations(entity_id, kind, direction);
    let total_relations = resolved.len();
    let relations = resolved
        .into_iter()
        .take(limit)
        .map(|relation| StructuralEdgeView {
            entity_id: stable_id(access.snapshot.index.as_ref(), relation.entity_id)
                .unwrap_or_else(|| format!("entity:{}", relation.entity_id.0)),
            label: relation.label,
            relation: relation.relation_type.to_string(),
            domain: relation.relation_type.domain().to_string(),
            source_file: access
                .snapshot
                .index
                .get_file_path_by_entity(relation.entity_id)
                .unwrap_or_default(),
        })
        .collect();
    Ok(StructuralView {
        relations,
        total_relations,
        truncated: total_relations > limit,
        stamp: access.stamp().await,
    })
}

/// Module relations (imports, exports, caller files) of one file.
pub async fn module(
    state: &SharedContext,
    project_id: i64,
    file: &str,
) -> Result<ModuleView, RelationServiceError> {
    if file.trim().is_empty() {
        return Err(RelationServiceError::InvalidInput(
            "file must not be empty".to_string(),
        ));
    }
    let access = relation_access(state, project_id).await?;
    let module = access.searcher.get_module_relations(file);
    let imports = module
        .imports
        .into_iter()
        .take(MAX_MODULE_EDGES)
        .map(|relation| ModuleEdgeView {
            entity_id: relation
                .callee_id
                .and_then(|id| stable_id(access.snapshot.index.as_ref(), id))
                .unwrap_or_default(),
            target: relation.callee_name,
            relation: relation.relation_type.to_string(),
            domain: relation.relation_type.domain().to_string(),
        })
        .collect();
    Ok(ModuleView {
        file: file.to_string(),
        imports,
        exports: module
            .exports
            .into_iter()
            .map(|id| {
                stable_id(access.snapshot.index.as_ref(), id)
                    .unwrap_or_else(|| format!("entity:{}", id.0))
            })
            .collect(),
        caller_files: module.callers,
        stamp: access.stamp().await,
    })
}

/// Cross-graph trace answer: contract neighborhood bridged into the
/// symbol graph, with every failed bridge reported as unresolved.
#[derive(Debug, Clone)]
pub struct GraphTraceView {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    pub unresolved: Vec<UnresolvedReference>,
    pub stamp: RelationStamp,
}

/// One symbol-graph entity a contract node or evidence bridges to.
struct BridgeSeed {
    entity: EntityId,
    /// Contract node the bridge edge starts from, when the bridge came
    /// from edge evidence rather than a symbol node itself.
    from: Option<NodeId>,
    evidence: Option<Evidence>,
}

/// Stable key for an evidence symbol (`Owner#method`, bare method or an
/// already scoped name) recorded in a contract edge.
fn evidence_symbol_key(file: &str, symbol: &str) -> StableSymbolKey {
    let scoped = if let Some((owner, method)) = symbol.split_once('#') {
        format!("{}::{}", owner.trim(), method.trim())
    } else {
        symbol.trim().to_string()
    };
    StableSymbolKey::synthetic(file, &scoped, EntityKind::Method)
}

/// Stable key reconstructed from a contract symbol node's file and scoped
/// name (or owner attribute plus node name).
fn contract_symbol_key(node: &GraphNode) -> Option<StableSymbolKey> {
    let file = node
        .file
        .clone()
        .or_else(|| node.attrs.get("file").cloned())
        .unwrap_or_default();
    if file.is_empty() {
        return None;
    }
    let scoped = match &node.scoped_name {
        Some(scoped) if !scoped.trim().is_empty() => scoped.trim().to_string(),
        _ => match node.attrs.get("owner") {
            Some(owner) if !owner.trim().is_empty() && !node.name.trim().is_empty() => {
                format!("{}::{}", owner.trim(), node.name.trim())
            }
            _ if !node.name.trim().is_empty() => node.name.trim().to_string(),
            _ => return None,
        },
    };
    Some(StableSymbolKey::synthetic(
        &file,
        &scoped,
        EntityKind::Method,
    ))
}

fn lookup_entity<I>(index: &I, key: &StableSymbolKey) -> Option<EntityId>
where
    I: SnapshotSymbolQueryOps,
{
    index.get_entity_id_by_stable_symbol_id(&key.stable_id().0)
}

/// Resolve the symbol-graph entity behind one contract symbol node.
///
/// The published stable id is tried first; the reconstructed key from the
/// node's file and scoped name is the fallback for payloads whose node id
/// is not yet in digest form.
fn bridge_symbol_node<I>(index: &I, node: &GraphNode) -> Option<EntityId>
where
    I: SnapshotSymbolQueryOps,
{
    if node.id.as_str().starts_with("sym_")
        && let Some(entity) = index.get_entity_id_by_stable_symbol_id(node.id.as_str())
    {
        return Some(entity);
    }
    let key = contract_symbol_key(node)?;
    lookup_entity(index, &key)
}

/// Breadth-first contract neighborhood within `depth` hops (both
/// directions), returned as induced nodes and edges in published order.
fn contract_neighborhood(
    graph: &ContractGraph,
    start: &NodeId,
    depth: usize,
) -> (Vec<GraphNode>, Vec<GraphEdge>) {
    let mut adjacency: BTreeMap<&NodeId, BTreeSet<&NodeId>> = BTreeMap::new();
    for edge in &graph.edges {
        adjacency.entry(&edge.from).or_default().insert(&edge.to);
        adjacency.entry(&edge.to).or_default().insert(&edge.from);
    }
    let mut visited: BTreeSet<NodeId> = BTreeSet::from([start.clone()]);
    let mut queue: VecDeque<(NodeId, usize)> = VecDeque::from([(start.clone(), 0)]);
    while let Some((current, level)) = queue.pop_front() {
        if level >= depth {
            continue;
        }
        let Some(neighbors) = adjacency.get(&current) else {
            continue;
        };
        for neighbor in neighbors {
            if visited.insert((*neighbor).clone()) {
                queue.push_back(((*neighbor).clone(), level + 1));
            }
        }
    }
    let nodes = visited
        .iter()
        .filter_map(|id| graph.node(id).cloned())
        .collect();
    let edges = graph
        .edges
        .iter()
        .filter(|edge| visited.contains(&edge.from) && visited.contains(&edge.to))
        .cloned()
        .collect();
    (nodes, edges)
}

/// Trace one contract node (or symbol seed) across both graphs.
///
/// The contract neighborhood within `depth` hops is bridged into the symbol
/// graph: symbol nodes and edge evidence resolve to symbol entities, each
/// expanded as a bounded ego neighborhood under the relation filter. A
/// bridge that finds no symbol counterpart is reported in `unresolved`
/// instead of silently breaking the chain. A node that is not in the
/// contract graph is resolved as a symbol seed and traced symbol-only.
pub async fn trace(
    state: &SharedContext,
    project_id: i64,
    node: &str,
    depth: usize,
    filter: &GraphFilterSpec,
) -> Result<GraphTraceView, RelationServiceError> {
    let filter = filter.to_filter()?;
    if depth == 0 || depth > MAX_TRACE_DEPTH {
        return Err(RelationServiceError::InvalidInput(format!(
            "depth must be within 1-{MAX_TRACE_DEPTH}"
        )));
    }
    if node.trim().is_empty() {
        return Err(RelationServiceError::InvalidInput(
            "node must not be empty".to_string(),
        ));
    }
    let access = relation_access(state, project_id).await?;
    let max_depth = relation_config(state, project_id).await?.max_call_depth;
    let stamp = access.stamp().await;
    let index = access.snapshot.index.as_ref();
    let start_id = NodeId(node.trim().to_string());
    let contract = index.contract_graph();

    let mut seeds: Vec<BridgeSeed> = Vec::new();
    let mut unresolved: Vec<UnresolvedReference> = Vec::new();
    let (mut nodes, mut edges) = (Vec::new(), Vec::new());

    let contract_start = contract
        .as_ref()
        .filter(|graph| graph.node(&start_id).is_some());
    if let Some(graph) = contract_start {
        let (contract_nodes, contract_edges) = contract_neighborhood(graph, &start_id, depth);
        for contract_node in &contract_nodes {
            if contract_node.kind.as_str() == NodeKind::SYMBOL {
                match bridge_symbol_node(index, contract_node) {
                    Some(entity) => seeds.push(BridgeSeed {
                        entity,
                        from: None,
                        evidence: None,
                    }),
                    None => unresolved.push(UnresolvedReference {
                        subject: contract_node.id.0.clone(),
                        kind: "graph_trace.bridge".to_string(),
                        reason: "contract symbol has no counterpart in the symbol graph"
                            .to_string(),
                        file: contract_node.file.clone().unwrap_or_default(),
                    }),
                }
            }
        }
        for edge in &contract_edges {
            for evidence in &edge.evidence {
                let Some(symbol) = evidence.symbol.as_deref().filter(|s| !s.trim().is_empty())
                else {
                    continue;
                };
                let key = evidence_symbol_key(&evidence.file, symbol);
                match lookup_entity(index, &key) {
                    Some(entity) => seeds.push(BridgeSeed {
                        entity,
                        from: Some(edge.from.clone()),
                        evidence: Some(evidence.clone()),
                    }),
                    None => unresolved.push(UnresolvedReference {
                        subject: symbol.trim().to_string(),
                        kind: "graph_trace.bridge".to_string(),
                        reason: "evidence symbol has no counterpart in the symbol graph"
                            .to_string(),
                        file: evidence.file.clone(),
                    }),
                }
            }
        }
        nodes = contract_nodes;
        edges = contract_edges;
    } else {
        let entity = resolve_seed_in(&access.snapshot, node.trim()).map_err(|error| {
            if contract.is_some() {
                RelationServiceError::UnknownContractNode {
                    id: node.trim().to_string(),
                }
            } else {
                error
            }
        })?;
        seeds.push(BridgeSeed {
            entity,
            from: None,
            evidence: None,
        });
    }

    // Deduplicate bridge targets, keeping the first record per entity so a
    // direct symbol node wins over later evidence hits for the same method.
    let mut seen_entities: HashSet<EntityId> = HashSet::new();
    seeds.retain(|seed| seen_entities.insert(seed.entity));

    let mut node_ids: HashSet<String> = nodes.iter().map(|node| node.id.0.clone()).collect();
    let mut edge_keys: HashSet<(String, String, String)> = edges
        .iter()
        .map(|edge| {
            (
                edge.from.0.clone(),
                edge.to.0.clone(),
                edge.query_relation(),
            )
        })
        .collect();
    let service = GraphService::new(access.searcher.clone());
    for seed in &seeds {
        if nodes.len() >= MAX_TRACE_NODES {
            break;
        }
        if let (Some(from), Some(evidence)) = (&seed.from, &seed.evidence)
            && node_ids.contains(from.as_str())
            && let Some(key) = index.get_symbol_key_by_entity_id(seed.entity)
        {
            let target = NodeId(key.stable_id().0);
            let bridge_kind = EdgeKind::new("graph.bridge").expect("static bridge kind");
            let key_tuple = (
                from.0.clone(),
                target.0.clone(),
                bridge_kind.as_str().to_string(),
            );
            if edge_keys.insert(key_tuple) {
                edges.push(
                    GraphEdge::new(from.clone(), target, bridge_kind, Confidence::Inferred)
                        .with_evidence(evidence.clone()),
                );
            }
        }
        let ego = service
            .ego_graph_with_options(
                seed.entity,
                depth.min(max_depth),
                GraphDirection::Both,
                &filter,
                GraphPagination::default(),
            )
            .map_err(map_graph_query_error)?;
        for symbol_node in ego.nodes {
            if nodes.len() >= MAX_TRACE_NODES {
                break;
            }
            if node_ids.insert(symbol_node.id.0.clone()) {
                nodes.push(symbol_node);
            }
        }
        for symbol_edge in ego.edges {
            if symbol_edge.edge_id.is_empty() {
                continue;
            }
            if edge_keys.insert((
                symbol_edge.from.0.clone(),
                symbol_edge.to.0.clone(),
                symbol_edge.query_relation(),
            )) {
                edges.push(symbol_edge);
            }
        }
    }
    edges.retain(|edge| {
        node_ids.contains(edge.from.as_str()) && node_ids.contains(edge.to.as_str())
    });
    unresolved.sort();
    unresolved.dedup();
    Ok(GraphTraceView {
        nodes,
        edges,
        unresolved,
        stamp,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_canonical_direction_labels() {
        for raw in ["in", "IN"] {
            assert_eq!(
                GraphDirectionSpec::parse(raw),
                Some(GraphDirectionSpec::Backward)
            );
        }
        for raw in ["out", "Out"] {
            assert_eq!(
                GraphDirectionSpec::parse(raw),
                Some(GraphDirectionSpec::Forward)
            );
        }
        assert_eq!(
            GraphDirectionSpec::parse("both"),
            Some(GraphDirectionSpec::Both)
        );
        for raw in ["backward", "forward", "up", "down", "sideways", ""] {
            assert_eq!(GraphDirectionSpec::parse(raw), None);
        }
    }

    #[test]
    fn parses_impact_scope() {
        assert_eq!(ImpactScope::parse("Entity"), Some(ImpactScope::Entity));
        assert_eq!(ImpactScope::parse("file"), Some(ImpactScope::File));
        assert_eq!(ImpactScope::parse("project"), None);
    }

    #[test]
    fn graph_filter_spec_validates_domains_and_types() {
        let spec = GraphFilterSpec {
            domains: vec!["call".to_string()],
            relation_types: vec!["call.direct".to_string(), "inheritance".to_string()],
            include_external: false,
        };
        let filter = spec.to_filter().expect("valid filter");
        assert_eq!(filter.relation_domains, vec!["call".to_string()]);
        assert_eq!(
            filter.relation_types,
            vec![
                cce_types::RelationType::DirectCall,
                cce_types::RelationType::Inheritance
            ]
        );
        assert!(!filter.include_external);

        let bad_type = GraphFilterSpec {
            relation_types: vec!["call.direct\" OR true".to_string()],
            ..GraphFilterSpec::default()
        };
        let error = bad_type.to_filter().expect_err("invalid type");
        assert!(matches!(error, RelationServiceError::InvalidInput(_)));
        assert!(error.to_string().contains("valid types:"));

        let bad_domain = GraphFilterSpec {
            domains: vec!["calls".to_string()],
            ..GraphFilterSpec::default()
        };
        assert!(matches!(
            bad_domain.to_filter(),
            Err(RelationServiceError::InvalidInput(_))
        ));
    }

    #[test]
    fn graph_view_truncation_only_considers_nodes() {
        let view = GraphView {
            nodes: Vec::new(),
            edges: Vec::new(),
            total_nodes: 4,
            total_edges: 9,
            stamp: RelationStamp {
                relation_epoch: 1,
                stale: None,
            },
        };
        assert!(view.truncated());
        let full_page = GraphView {
            nodes: (0..4)
                .map(|index| {
                    GraphNode::new(
                        NodeId(format!("n{index}")),
                        NodeKind("function".to_string()),
                        format!("n{index}"),
                    )
                })
                .collect(),
            edges: Vec::new(),
            total_nodes: 4,
            total_edges: 9,
            stamp: RelationStamp {
                relation_epoch: 1,
                stale: None,
            },
        };
        assert!(!full_page.truncated());
    }

    #[test]
    fn evidence_symbol_key_uses_scoped_method_form() {
        let key = evidence_symbol_key("src/OrderController.java", "OrderController#create");
        assert_eq!(key.scoped_name, "OrderController::create");
        assert_eq!(key.kind, EntityKind::Method);
        let bare = evidence_symbol_key("src/A.java", "run");
        assert_eq!(bare.scoped_name, "run");
        let scoped = evidence_symbol_key("src/A.java", "A::run");
        assert_eq!(scoped.scoped_name, "A::run");
    }

    #[test]
    fn contract_symbol_key_falls_back_to_owner_attr() {
        let node = GraphNode::new(
            NodeId("sym:src/A.java::A::run".to_string()),
            NodeKind(NodeKind::SYMBOL.to_string()),
            "run",
        )
        .with_file("src/A.java")
        .with_attr("owner", "A");
        let key = contract_symbol_key(&node).expect("key");
        assert_eq!(key.scoped_name, "A::run");
        assert_eq!(key.file_path, "src/A.java");
    }

    #[test]
    fn contract_neighborhood_is_depth_bounded_and_induced() {
        let endpoint = NodeId::http("get", "/order/{id}");
        let dto = NodeId::dto("OrderRespVO");
        let table = NodeId::table("order_item");
        let symbol = NodeId::stable_symbol(&StableSymbolKey::synthetic(
            "src/OrderController.java",
            "OrderController::get",
            EntityKind::Method,
        ));
        let nodes = vec![
            GraphNode::new(
                endpoint.clone(),
                NodeKind("http_endpoint".to_string()),
                "ep",
            ),
            GraphNode::new(
                symbol.clone(),
                NodeKind(NodeKind::SYMBOL.to_string()),
                "get",
            ),
            GraphNode::new(dto.clone(), NodeKind(NodeKind::DTO.to_string()), "dto"),
            GraphNode::new(
                table.clone(),
                NodeKind(NodeKind::TABLE.to_string()),
                "table",
            ),
        ];
        let mut nodes = nodes;
        nodes.sort_by(|left, right| left.id.cmp(&right.id));
        let edges = vec![
            GraphEdge::new(
                endpoint.clone(),
                symbol.clone(),
                EdgeKind::new("http.handled_by").expect("kind"),
                Confidence::Extracted,
            ),
            GraphEdge::new(
                endpoint.clone(),
                dto.clone(),
                EdgeKind::new("dto.returns").expect("kind"),
                Confidence::Extracted,
            ),
            GraphEdge::new(
                dto.clone(),
                table.clone(),
                EdgeKind::new("sql.reads_table").expect("kind"),
                Confidence::Inferred,
            ),
        ];
        let graph = ContractGraph {
            nodes,
            edges,
            unresolved: Vec::new(),
        };
        let (one_hop_nodes, one_hop_edges) = contract_neighborhood(&graph, &endpoint, 1);
        assert_eq!(one_hop_nodes.len(), 3);
        assert_eq!(one_hop_edges.len(), 2);
        let (two_hop_nodes, two_hop_edges) = contract_neighborhood(&graph, &endpoint, 2);
        assert_eq!(two_hop_nodes.len(), 4);
        assert_eq!(two_hop_edges.len(), 3);
    }
}
