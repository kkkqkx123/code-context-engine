//! Entity query models

use serde::{Deserialize, Serialize};

use super::response::{
    DEFAULT_ENTITY_SEARCH_LIMIT, DEFAULT_RELATION_LIMIT, PageMeta, RelationMeta,
};
use utoipa::{IntoParams, ToSchema};

/// Function detail response
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct FunctionDetailResponse {
    #[serde(flatten)]
    pub relation: RelationMeta,
    pub function: FunctionInfo,
}

/// Function information
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct FunctionInfo {
    /// Stable symbol ID (string)
    pub id: String,
    pub name: String,
    pub signature: String,
    pub file_path: String,
    pub start_line: u32,
    pub end_line: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc_comment: Option<String>,
}

/// Function calls response
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct FunctionCallsResponse {
    #[serde(flatten)]
    pub relation: RelationMeta,
    pub function_id: String,
    pub function_name: String,
    pub callees: Vec<CallChainNode>,
    #[serde(flatten)]
    pub page: PageMeta,
}

/// Function callers response
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct FunctionCallersResponse {
    #[serde(flatten)]
    pub relation: RelationMeta,
    pub function_id: String,
    pub function_name: String,
    pub callers: Vec<CallChainNode>,
    #[serde(flatten)]
    pub page: PageMeta,
}

/// Call chain node
#[derive(Debug, Serialize, Deserialize, Clone, ToSchema)]
pub struct CallChainNode {
    /// Resolved stable symbol id; `None` for an unresolved external target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub function_id: Option<String>,
    pub function_name: String,
    /// Project-relative file path; `None` for an external target outside the project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_path: Option<String>,
    /// Whether this node is an external target outside the indexed project symbols.
    pub is_external: bool,
    pub depth: usize,
    pub relation_type: String,
    /// One-based line of the call site, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call_line: Option<usize>,
}

/// Call chain response
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct CallChainResponse {
    #[serde(flatten)]
    pub relation: RelationMeta,
    pub function_id: String,
    pub function_name: String,
    pub direction: CallChainDirection,
    /// Effective maximum depth after applying project configuration limits.
    pub max_depth: usize,
    #[serde(flatten)]
    pub page: PageMeta,
    pub call_chain: Vec<CallChainNode>,
}

/// Traversal direction of a call-chain query: `out` follows callees,
/// `in` follows callers. Direct callees/callers listings ignore it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CallChainDirection {
    /// Follow callees (forward in call-graph terms).
    #[default]
    Out,
    /// Follow callers (backward in call-graph terms).
    In,
}

impl CallChainDirection {
    /// Parse a wire label, case-insensitively.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "out" => Some(Self::Out),
            "in" => Some(Self::In),
            _ => None,
        }
    }

    /// Stable wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Out => "out",
            Self::In => "in",
        }
    }
}

impl std::fmt::Display for CallChainDirection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Query parameters shared by the direct callees/callers listings and the
/// call-chain traversal. The direct listings ignore `direction` and
/// `max_depth`; the chain traversal uses both.
#[derive(Debug, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct EntityRelationQuery {
    /// Traversal direction for call-chain queries: `out` (callees) or `in` (callers).
    #[serde(default)]
    pub direction: CallChainDirection,
    /// Maximum traversal depth (must be at least 1; clamped by project config
    /// and echoed back as the effective depth).
    #[serde(default = "default_query_max_depth")]
    pub max_depth: usize,
    #[serde(default)]
    pub offset: usize,
    #[serde(default = "default_query_limit")]
    pub limit: usize,
    /// Exclude entities located in test files
    #[serde(default)]
    pub exclude_tests: bool,
    /// Keep only entities under this directory prefix
    #[serde(default)]
    pub directory_prefix: Option<String>,
    /// Exact file paths to exclude; repeat the parameter per path.
    #[serde(default)]
    pub excluded_files: Vec<String>,
    /// Coarse relation domains to keep (`call`, `dependency`, `structural`,
    /// `reference`, `template`, `other`); repeat per domain. Empty defaults
    /// to the `call` domain on these endpoints.
    #[serde(default)]
    pub domains: Vec<String>,
    /// Whether relations pointing outside the project are kept (default false).
    #[serde(default)]
    pub include_external: bool,
}

/// Call path query parameters
#[derive(Debug, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CallPathQuery {
    pub start_id: String,
    pub end_id: String,
    /// Maximum path depth (must be at least 1; clamped by project config).
    #[serde(default = "default_max_depth")]
    pub max_depth: usize,
}

/// Call path response
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct CallPathResponse {
    #[serde(flatten)]
    pub relation: RelationMeta,
    pub start_function_id: String,
    pub end_function_id: String,
    pub path_found: bool,
    pub path: Vec<CallChainNode>,
    pub path_length: usize,
}

/// Class inheritance response
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ClassInheritanceResponse {
    #[serde(flatten)]
    pub relation: RelationMeta,
    pub class_id: String,
    pub class_name: String,
    pub base_classes: Vec<ClassRelation>,
    pub derived_classes: Vec<ClassRelation>,
}

/// Class relation
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ClassRelation {
    pub class_id: String,
    pub class_name: String,
    pub file_path: String,
    pub depth: usize,
}

/// Class implementations response
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ClassImplementationsResponse {
    #[serde(flatten)]
    pub relation: RelationMeta,
    pub class_id: String,
    pub class_name: String,
    pub implemented_interfaces: Vec<InterfaceRelation>,
    pub implementing_classes: Vec<ClassRelation>,
}

/// Interface relation
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct InterfaceRelation {
    pub interface_id: String,
    pub interface_name: String,
    pub file_path: String,
}

/// Query parameters for classification filtering
#[derive(Debug, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ClassificationQueryParams {
    /// Maximum number of results (default 100, range 1..=1000).
    pub limit: Option<usize>,
}

/// Classification statistics response
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ClassificationStatsResponse {
    #[serde(flatten)]
    pub relation: RelationMeta,
    /// Per-classification counts
    pub stats: std::collections::HashMap<String, usize>,
    /// Total number of classified relations
    pub total: usize,
}

/// Classification detail response: the relations plus the count returned.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ClassificationRelationsResponse {
    #[serde(flatten)]
    pub relation: RelationMeta,
    pub relations: Vec<ClassificationRelation>,
    /// The backend returns at most the requested limit without a
    /// pre-pagination total, so `total` is null and `truncated` reports
    /// whether the probe filled the limit.
    #[serde(flatten)]
    pub page: PageMeta,
}

/// One resolved relation in an external-call classification detail view.
///
/// This is a deliberate projection of the indexer's `ResolvedRelation`: only
/// fields that a console can render are part of the wire contract, so adding
/// an internal field cannot silently change the HTTP response.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ClassificationRelation {
    /// Stable symbol id of the caller.
    pub caller_stable_id: String,
    /// Caller name, or `Unknown` when the snapshot has no function record.
    pub caller_name: String,
    /// File that contains the call site.
    pub caller_file_path: String,
    /// Stable symbol id of the callee, absent for external references.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callee_stable_id: Option<String>,
    /// Callee name as extracted or resolved.
    pub callee_name: String,
    /// Wire name of the relation type, e.g. `call.method`.
    pub relation_type: String,
    /// Canonical classification label: stdlib, external, dev, local, unknown.
    pub classification: String,
    /// Library, package or raw target carried by the classification, if any.
    pub external_target: Option<String>,
    pub is_external: bool,
    /// One-based line of the call site.
    pub call_line: usize,
    pub overload_signature: Option<String>,
    pub call_frequency: u64,
}

/// Entity search request (portable substring syntax)
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct EntitySearchRequest {
    /// Space-separated substring terms, combined with AND over entity name,
    /// signature and scoped name; at most 8 terms are used.
    ///
    /// FTS5-only syntax (prefix `*`, phrases, boolean operators, field
    /// qualifiers) is a local-backend enhancement, not portable across
    /// storage backends, and must not be relied upon by callers.
    pub query: String,
    /// Project ID to search within (must be positive).
    pub project_id: i64,
    /// Maximum number of results
    #[serde(default = "default_entity_search_limit")]
    pub limit: usize,
    /// Restrict results to these entity kinds (e.g. `function`, `method`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kinds: Vec<String>,
}

/// Entity search result
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct EntitySearchResult {
    /// Stable symbol ID from the relation snapshot symbol key, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stable_id: Option<String>,
    pub name: String,
    pub kind: String,
    pub file_id: i64,
    /// Project-relative file path resolved from `file_id`. `None` when the
    /// file row is missing, so callers without a second lookup stay actionable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    /// One-based start line in the source file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_line: Option<u32>,
    /// One-based end line in the source file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub depth: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<i64>,
    pub project_id: i64,
    pub rank: f32,
}

/// Entity search response
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct EntitySearchResponse {
    #[serde(flatten)]
    pub page: PageMeta,
    pub items: Vec<EntitySearchResult>,
    pub elapsed_ms: u64,
}

fn default_max_depth() -> usize {
    10
}

fn default_query_max_depth() -> usize {
    3
}

fn default_query_limit() -> usize {
    DEFAULT_RELATION_LIMIT
}

fn default_entity_search_limit() -> usize {
    DEFAULT_ENTITY_SEARCH_LIMIT
}
