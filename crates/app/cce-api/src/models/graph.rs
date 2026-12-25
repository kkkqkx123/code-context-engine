//! Graph query models
//!
//! Response shapes for the project-scoped graph retrieval endpoints.
//! Nodes and edges follow the node-link layout shared with the
//! orchestrator graph service.

use serde::{Deserialize, Serialize};

use super::response::{
    DEFAULT_CYCLE_LIMIT, DEFAULT_GRAPH_PAGE_LIMIT, DEFAULT_STRUCTURAL_LIMIT, PageMeta, RelationMeta,
};
use utoipa::{IntoParams, ToSchema};

/// Maximum length of a stable entity id accepted by graph endpoints.
///
/// Entity ids are stable symbol ids of the form `sym_…`.
/// Anything above this limit is either pathological input or attacker-supplied.
pub const MAX_ID_LEN: usize = 512;
/// Maximum label length; values above this are rejected by `validate`.
pub const MAX_LABEL_LEN: usize = 1024;
/// Maximum source file path length.
pub const MAX_SOURCE_PATH_LEN: usize = 1024;
/// Maximum relation string length.
pub const MAX_RELATION_LEN: usize = 128;

/// A node in a returned subgraph.
///
/// `kind` is the serde-serialized value of `cce_types::EntityKind`
/// (e.g. `"function"`, `"class"`, `"interface"`). It is validated against
/// the known kind set before being sent over the wire so callers never
/// encounter arbitrary strings for this field.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GraphNode {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub source_file: String,
    pub source_location: String,
    /// Scoped symbol name from the symbol table, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scoped_name: Option<String>,
    /// Formatted signature of the defining entity, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

/// An edge in a returned subgraph.
///
/// `confidence` is the evidence strength serialized as lowercase snake_case
/// (`"extracted"`, `"inferred"`, `"heuristic"`). Whether the target lies
/// outside the project is carried separately by `is_external`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GraphEdge {
    pub source: String,
    pub target: String,
    pub relation: String,
    /// Coarse relation domain derived by the backend (`call`, `dependency`,
    /// `structural`, `reference`, `template`, `other`); authoritative
    /// classification, frontend must not re-derive it from `relation`.
    pub domain: String,
    pub confidence: String,
    /// How the call site invokes the target (`direct`, `instance_method`, ...),
    /// when the edge carries call context.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_context: Option<String>,
    /// True when the edge points outside the indexed project.
    #[serde(default)]
    pub is_external: bool,
    /// Structural bearing: the relation type's intrinsic link strength scaled
    /// by how many call sites the caller uses to reach the target. Not a
    /// confidence level — confidence is carried on its own field.
    #[serde(default = "default_edge_weight")]
    pub weight: f32,
    /// Conditional-compilation guard the calling entity carries, when it has
    /// one. The edge exists only under that predicate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cfg_condition: Option<String>,
    /// Call-site byte span for call-class edges; absent for non-call edges.
    /// Edge counts are per call site when present, per entity pair otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callsite: Option<String>,
    /// Stable edge identity over `(source, target, relation[, callsite])`.
    pub edge_id: String,
}

impl GraphNode {
    /// Validate field sizes. Returns the node if every bound is respected,
    /// an error message otherwise.
    pub fn validate(&self) -> Result<(), String> {
        if self.id.is_empty() {
            return Err("GraphNode.id must not be empty".into());
        }
        if self.id.len() > MAX_ID_LEN {
            return Err(format!(
                "GraphNode.id length {} exceeds {MAX_ID_LEN} bytes",
                self.id.len()
            ));
        }
        if self.kind.is_empty() {
            return Err("GraphNode.kind must not be empty".into());
        }
        if self.kind.len() > 64 {
            return Err(format!("GraphNode.kind exceeds 64 bytes: {}", self.kind));
        }
        if self.label.len() > MAX_LABEL_LEN {
            return Err(format!(
                "GraphNode.label exceeds {MAX_LABEL_LEN} bytes for id {}",
                self.id
            ));
        }
        if self.source_file.len() > MAX_SOURCE_PATH_LEN {
            return Err(format!(
                "GraphNode.source_file exceeds {MAX_SOURCE_PATH_LEN} bytes for id {}",
                self.id
            ));
        }
        Ok(())
    }
}

impl GraphEdge {
    /// Validate edge field sizes.
    pub fn validate(&self) -> Result<(), String> {
        if self.source.is_empty() {
            return Err("GraphEdge.source must not be empty".into());
        }
        if self.target.is_empty() {
            return Err("GraphEdge.target must not be empty".into());
        }
        if self.source.len() > MAX_ID_LEN {
            return Err(format!("GraphEdge.source exceeds {MAX_ID_LEN} bytes"));
        }
        if self.target.len() > MAX_ID_LEN {
            return Err(format!("GraphEdge.target exceeds {MAX_ID_LEN} bytes"));
        }
        if self.relation.is_empty() {
            return Err("GraphEdge.relation must not be empty".into());
        }
        if self.relation.len() > MAX_RELATION_LEN {
            return Err(format!(
                "GraphEdge.relation exceeds {MAX_RELATION_LEN} bytes: {}",
                self.relation
            ));
        }
        if self.confidence.is_empty() {
            return Err("GraphEdge.confidence must not be empty".into());
        }
        Ok(())
    }
}

/// A materialized subgraph: nodes plus induced edges.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct SubGraph {
    /// Nodes in encounter order, deduplicated by id.
    pub nodes: Vec<GraphNode>,
    /// Edges whose endpoints are both present.
    pub edges: Vec<GraphEdge>,
}

/// Traversal direction shared by the graph query endpoints.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum GraphDirection {
    /// Follow edges into the seed (callers, dependents).
    In,
    /// Follow edges out of the seed (callees, dependencies).
    Out,
    /// Follow edges in both directions.
    #[default]
    Both,
}

impl GraphDirection {
    /// Parse a wire label, case-insensitively.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "in" => Some(Self::In),
            "out" => Some(Self::Out),
            "both" => Some(Self::Both),
            _ => None,
        }
    }

    /// Stable wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::In => "in",
            Self::Out => "out",
            Self::Both => "both",
        }
    }
}

impl std::fmt::Display for GraphDirection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Granularity of a graph analysis: entity-level or file-level.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum GraphLevel {
    /// Entity-level graph (default).
    #[default]
    Entity,
    /// File-level dependency graph.
    File,
}

impl GraphLevel {
    /// Parse a wire label, case-insensitively.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "entity" => Some(Self::Entity),
            "file" => Some(Self::File),
            _ => None,
        }
    }

    /// Stable wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Entity => "entity",
            Self::File => "file",
        }
    }
}

impl std::fmt::Display for GraphLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Typed structural/frontend relation family rooted at an entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum StructuralKind {
    TraitBound,
    ChildElements,
    ParentElement,
    EventHandlers,
    HandlerElements,
    ParameterBindings,
    TemplateReferences,
    TemplateRefOwners,
}

impl StructuralKind {
    /// Parse a wire label.
    pub fn parse(raw: &str) -> Option<Self> {
        Some(match raw.trim() {
            "trait_bound" => Self::TraitBound,
            "child_elements" => Self::ChildElements,
            "parent_element" => Self::ParentElement,
            "event_handlers" => Self::EventHandlers,
            "handler_elements" => Self::HandlerElements,
            "parameter_bindings" => Self::ParameterBindings,
            "template_references" => Self::TemplateReferences,
            "template_ref_owners" => Self::TemplateRefOwners,
            _ => return None,
        })
    }

    /// Stable wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TraitBound => "trait_bound",
            Self::ChildElements => "child_elements",
            Self::ParentElement => "parent_element",
            Self::EventHandlers => "event_handlers",
            Self::HandlerElements => "handler_elements",
            Self::ParameterBindings => "parameter_bindings",
            Self::TemplateReferences => "template_references",
            Self::TemplateRefOwners => "template_ref_owners",
        }
    }
}

impl std::fmt::Display for StructuralKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Ego neighborhood query parameters.
#[derive(Debug, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct EgoQuery {
    pub entity_id: String,
    /// Traversal depth (default 2, minimum 1).
    #[serde(default = "default_ego_depth")]
    pub depth: usize,
    /// Direction: `out`, `in`, or `both` (default `both`).
    #[serde(default)]
    pub direction: GraphDirection,
    #[serde(default)]
    pub offset: usize,
    #[serde(default = "default_graph_page_limit")]
    pub limit: usize,
    #[serde(default)]
    pub domains: Vec<String>,
    /// Exact relation types to keep; repeat per type. Empty keeps all.
    #[serde(default)]
    pub relation_types: Vec<String>,
    #[serde(default)]
    pub include_external: bool,
}

/// Two-point path query parameters.
#[derive(Debug, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct GraphPathQuery {
    pub start: String,
    pub end: String,
    #[serde(default = "default_path_depth")]
    pub max_depth: usize,
    #[serde(default)]
    pub domains: Vec<String>,
    /// Exact relation types to keep; repeat per type. Empty keeps all.
    #[serde(default)]
    pub relation_types: Vec<String>,
    #[serde(default)]
    pub include_external: bool,
}

/// Explicit entity set query parameters (stable ids, repeated).
#[derive(Debug, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SubgraphQuery {
    pub ids: Vec<String>,
    #[serde(default)]
    pub offset: usize,
    #[serde(default = "default_graph_page_limit")]
    pub limit: usize,
    #[serde(default)]
    pub domains: Vec<String>,
    /// Exact relation types to keep; repeat per type. Empty keeps all.
    #[serde(default)]
    pub relation_types: Vec<String>,
    #[serde(default)]
    pub include_external: bool,
}

/// Full export query parameters.
#[derive(Debug, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ExportQuery {
    #[serde(default = "default_export_limit")]
    pub limit: usize,
    #[serde(default)]
    pub offset: usize,
    #[serde(default)]
    pub domains: Vec<String>,
    /// Exact relation types to keep; repeat per type. Empty keeps all.
    #[serde(default)]
    pub relation_types: Vec<String>,
    #[serde(default)]
    pub include_external: bool,
}

/// Connected component query parameters.
#[derive(Debug, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ComponentsQuery {
    #[serde(default)]
    pub offset: usize,
    #[serde(default = "default_graph_page_limit")]
    pub limit: usize,
    #[serde(default)]
    pub domains: Vec<String>,
    /// Exact relation types to keep; repeat per type. Empty keeps all.
    #[serde(default)]
    pub relation_types: Vec<String>,
    #[serde(default)]
    pub include_external: bool,
}

/// File impact query parameters.
#[derive(Debug, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ImpactQuery {
    pub file: String,
}

/// Entity impact query parameters.
#[derive(Debug, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct EntityImpactQuery {
    pub entity_id: String,
    #[serde(default = "default_impact_depth")]
    pub max_depth: usize,
    /// `entity` (default) uses entity-level edges; `file` uses file-level
    /// dependency graph after locating the entity's file.
    #[serde(default)]
    pub scope: GraphLevel,
}

/// Dependency cycle query parameters.
#[derive(Debug, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CyclesQuery {
    /// Granularity of the cycle probe.
    #[serde(default)]
    pub level: GraphLevel,
    #[serde(default = "default_cycle_limit")]
    pub limit: usize,
}

/// Structural relation query parameters.
///
/// Selects one of the typed structural/frontend relation families rooted at an
/// entity.
#[derive(Debug, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct StructuralQuery {
    pub entity_id: String,
    /// Relation family to resolve.
    pub kind: StructuralKind,
    /// `out` follows the family forward, `in` follows it in reverse.
    /// `both` is rejected on this endpoint.
    #[serde(default = "default_structural_direction")]
    pub direction: GraphDirection,
    #[serde(default = "default_structural_limit")]
    pub limit: usize,
}

/// Subgraph response (ego, subgraph, export).
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct GraphSubgraphResponse {
    #[serde(flatten)]
    pub relation: RelationMeta,
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    #[serde(default)]
    pub total_nodes: usize,
    #[serde(default)]
    pub total_edges: usize,
    /// Whether the result was truncated due to safety limits.
    #[serde(default)]
    pub truncated: bool,
}

/// Path response.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct GraphPathResponse {
    #[serde(flatten)]
    pub relation: RelationMeta,
    pub path_found: bool,
    #[serde(default)]
    pub nodes: Vec<GraphNode>,
    #[serde(default)]
    pub edges: Vec<GraphEdge>,
}

/// Connected components response (stable id groups).
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct GraphComponentsResponse {
    #[serde(flatten)]
    pub relation: RelationMeta,
    pub components: Vec<Vec<String>>,
    /// Component count before pagination.
    #[serde(default)]
    pub total_components: usize,
    /// Whether the component list was cut by the page limit.
    #[serde(default)]
    pub truncated: bool,
}

/// Community query parameters.
#[derive(Debug, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CommunitiesQuery {
    #[serde(default)]
    pub offset: usize,
    #[serde(default = "default_graph_page_limit")]
    pub limit: usize,
    #[serde(default)]
    pub domains: Vec<String>,
    /// Exact relation types to keep; repeat per type. Empty keeps all.
    #[serde(default)]
    pub relation_types: Vec<String>,
    #[serde(default)]
    pub include_external: bool,
    /// Modularity resolution; larger values yield more communities.
    #[serde(default = "default_community_resolution")]
    pub resolution: f64,
    /// Optional hub-exclusion percentile in `[0, 100)`; omitted or empty disables.
    #[serde(default, deserialize_with = "deserialize_hub_percentile")]
    pub hub_percentile: Option<f64>,
}

fn deserialize_hub_percentile<'de, D>(deserializer: D) -> Result<Option<f64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Option::<String>::deserialize(deserializer)?;
    match raw.as_deref().map(str::trim) {
        None | Some("") => Ok(None),
        Some(text) => text
            .parse::<f64>()
            .map(Some)
            .map_err(serde::de::Error::custom),
    }
}

/// One community in a response.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct GraphCommunityView {
    /// Stable ids of members in ascending order.
    pub members: Vec<String>,
    /// Intra-community edge density in `0.0..=1.0`.
    #[serde(default)]
    pub cohesion: f64,
    /// Stable id of the highest-degree member, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hub: Option<String>,
}

/// Community partition response (stable id groups with metadata).
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct GraphCommunitiesResponse {
    #[serde(flatten)]
    pub relation: RelationMeta,
    pub communities: Vec<GraphCommunityView>,
    /// Community count before pagination.
    #[serde(default)]
    pub total_communities: usize,
    /// Whether the community list was cut by the page limit.
    #[serde(default)]
    pub truncated: bool,
}

/// File impact response.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct GraphImpactResponse {
    #[serde(flatten)]
    pub relation: RelationMeta,
    pub changed_file: String,
    /// Dependents exactly one hop away.
    pub direct_dependents: Vec<String>,
    /// Dependents two or more hops away; disjoint from `direct_dependents`.
    pub indirect_dependents: Vec<String>,
    pub impact_score: f64,
}

/// Entity impact response.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct GraphEntityImpactResponse {
    #[serde(flatten)]
    pub relation: RelationMeta,
    pub changed_entity: String,
    /// Callers exactly one hop away.
    pub direct_dependents: Vec<String>,
    /// Callers two or more hops away; disjoint from `direct_dependents`.
    pub indirect_dependents: Vec<String>,
    pub impact_score: f64,
}

/// One dependency cycle: the members in traversal order, last member calling
/// back into the first.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct GraphCycle {
    /// Stable symbol ids for `level=entity`, project paths for `level=file`.
    pub members: Vec<String>,
}

/// Dependency cycles response.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct GraphCyclesResponse {
    #[serde(flatten)]
    pub relation: RelationMeta,
    pub level: GraphLevel,
    pub cycles: Vec<GraphCycle>,
    /// Bounded probe accounting: `total` is null (the true project cycle
    /// count is not computed), `returned` counts this probe's cycles, and
    /// `truncated` indicates the probe reached `limit`.
    #[serde(flatten)]
    pub page: PageMeta,
}

/// One relation inside a structural answer.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct StructuralRelation {
    /// Stable symbol id of the counterparty.
    pub entity_id: String,
    /// Human-readable name of the counterparty.
    pub label: String,
    /// Relation type string (`trait_bound`, `contains.element`, ...).
    pub relation: String,
    /// Coarse relation domain of `relation`.
    pub domain: String,
    /// Source file of the counterparty.
    pub source_file: String,
}

/// One structural relation family resolved for an entity.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct GraphStructuralResponse {
    #[serde(flatten)]
    pub relation: RelationMeta,
    /// The requested relation family.
    pub kind: StructuralKind,
    /// The requested direction (`out` or `in`).
    pub direction: GraphDirection,
    pub relations: Vec<StructuralRelation>,
    /// Relation count before the `limit` cap.
    #[serde(default)]
    pub total_relations: usize,
    /// Whether more relations exist than were returned.
    #[serde(default)]
    pub truncated: bool,
}

/// Cross-graph trace query parameters.
///
/// `node` accepts a contract node id or a symbol seed (stable symbol id,
/// scoped name, optionally file-qualified).
#[derive(Debug, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct GraphTraceQuery {
    pub node: String,
    /// Traversal depth applied to both graphs (default 3, minimum 1).
    #[serde(default = "default_trace_depth")]
    pub depth: usize,
    #[serde(default)]
    pub domains: Vec<String>,
    #[serde(default)]
    pub include_external: bool,
}

fn default_trace_depth() -> usize {
    3
}

/// Cross-graph trace response.
///
/// Nodes and edges merge the contract neighborhood with the bridged symbol
/// neighborhoods in one node-link shape; bridges that found no symbol
/// counterpart are listed in `unresolved`.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct GraphTraceResponse {
    #[serde(flatten)]
    pub relation: RelationMeta,
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    #[serde(default)]
    pub unresolved: Vec<super::contract::ContractUnresolved>,
}

fn default_edge_weight() -> f32 {
    1.0
}

fn default_ego_depth() -> usize {
    2
}

fn default_path_depth() -> usize {
    10
}

fn default_impact_depth() -> usize {
    10
}

fn default_cycle_limit() -> usize {
    DEFAULT_CYCLE_LIMIT
}

fn default_structural_direction() -> GraphDirection {
    GraphDirection::Out
}

fn default_structural_limit() -> usize {
    DEFAULT_STRUCTURAL_LIMIT
}

fn default_export_limit() -> usize {
    DEFAULT_GRAPH_PAGE_LIMIT
}

fn default_graph_page_limit() -> usize {
    DEFAULT_GRAPH_PAGE_LIMIT
}

fn default_community_resolution() -> f64 {
    1.0
}

/// File module relation query parameters.
#[derive(Debug, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ModuleQuery {
    pub file: String,
}

/// One module-level relation of a file.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ModuleRelation {
    /// Stable symbol id of the imported/calling entity, or empty for edges
    /// that originate at the file itself.
    #[serde(default)]
    pub entity_id: String,
    /// Raw relation target as written in the source.
    pub target: String,
    /// Relation type string (`dependency.import.standard`, `call.direct`, ...).
    pub relation: String,
    /// Coarse relation domain of `relation`.
    pub domain: String,
}

/// File module relations response.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct GraphModuleResponse {
    #[serde(flatten)]
    pub relation: RelationMeta,
    pub file: String,
    /// Stable symbol ids exported by the file.
    pub exports: Vec<String>,
    /// Files whose module-level edges target this file.
    pub caller_files: Vec<String>,
    /// Module-level edges originating at the file.
    pub imports: Vec<ModuleRelation>,
}
