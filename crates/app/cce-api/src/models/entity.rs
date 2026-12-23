//! Entity query models

use serde::{Deserialize, Serialize};

use super::response::RelationCapabilityInfo;
use utoipa::{IntoParams, ToSchema};

/// Function detail response
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct FunctionDetailResponse {
    pub success: bool,
    pub relation_epoch: i64,
    pub function: FunctionInfo,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relation_info: Option<RelationCapabilityInfo>,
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
    pub success: bool,
    pub relation_epoch: i64,
    pub function_id: String,
    pub function_name: String,
    pub callees: Vec<CallChainNode>,
    pub total_callees: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relation_info: Option<RelationCapabilityInfo>,
}

/// Function callers response
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct FunctionCallersResponse {
    pub success: bool,
    pub relation_epoch: i64,
    pub function_id: String,
    pub function_name: String,
    pub callers: Vec<CallChainNode>,
    pub total_callers: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relation_info: Option<RelationCapabilityInfo>,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call_line: Option<usize>,
}

/// Call chain response
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct CallChainResponse {
    pub success: bool,
    pub relation_epoch: i64,
    pub function_id: String,
    pub function_name: String,
    pub direction: String,
    /// Effective maximum depth after applying project configuration limits.
    pub max_depth: usize,
    /// Nodes matching the query after filters, before pagination.
    pub total: usize,
    /// Number of nodes in this response page.
    pub returned: usize,
    pub call_chain: Vec<CallChainNode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relation_info: Option<RelationCapabilityInfo>,
}

/// Query parameters for callees/callers listings (one-hop edge queries).
#[derive(Debug, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DirectCallsQueryParams {
    #[serde(default)]
    pub offset: Option<usize>,
    #[serde(default = "default_query_limit")]
    pub limit: usize,
    /// Exclude entities located in test files
    #[serde(default)]
    pub exclude_tests: Option<bool>,
    /// Keep only entities under this directory prefix
    #[serde(default)]
    pub directory_prefix: Option<String>,
    /// Comma-separated exact file paths to exclude
    #[serde(default)]
    pub excluded_files: Option<String>,
    /// Comma-separated coarse domains; defaults to `call` when omitted.
    #[serde(default)]
    pub domains: Option<String>,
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
    pub success: bool,
    pub relation_epoch: i64,
    pub start_function_id: String,
    pub end_function_id: String,
    pub path_found: bool,
    pub path: Vec<CallChainNode>,
    pub path_length: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relation_info: Option<RelationCapabilityInfo>,
}

/// Class inheritance response
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ClassInheritanceResponse {
    pub success: bool,
    pub relation_epoch: i64,
    pub class_id: String,
    pub class_name: String,
    pub base_classes: Vec<ClassRelation>,
    pub derived_classes: Vec<ClassRelation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relation_info: Option<RelationCapabilityInfo>,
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
    pub success: bool,
    pub relation_epoch: i64,
    pub class_id: String,
    pub class_name: String,
    pub implemented_interfaces: Vec<InterfaceRelation>,
    pub implementing_classes: Vec<ClassRelation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relation_info: Option<RelationCapabilityInfo>,
}

/// Interface relation
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct InterfaceRelation {
    pub interface_id: String,
    pub interface_name: String,
    pub file_path: String,
}

/// File-scope filter parameters shared by relation query endpoints.
#[derive(Debug, Clone, Default, Serialize, Deserialize, IntoParams, ToSchema)]
pub struct RelationFilterParams {
    /// Exclude entities located in test files
    #[serde(default)]
    pub exclude_tests: Option<bool>,
    /// Keep only entities under this directory prefix
    #[serde(default)]
    pub directory_prefix: Option<String>,
    /// Comma-separated exact file paths to exclude
    #[serde(default)]
    pub excluded_files: Option<String>,
    /// Keep only relations in these coarse domains (`call`, `dependency`,
    /// `structural`, `reference`, `template`, `other`).
    #[serde(default)]
    pub domains: Option<String>,
    /// Whether relations pointing outside the project are kept (default false).
    #[serde(default)]
    pub include_external: bool,
}

/// Query parameters for callees/callers queries
#[derive(Debug, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CallChainQueryParams {
    /// Maximum traversal depth (must be at least 1; clamped by project config).
    /// Maximum traversal depth (must be at least 1; clamped by project config).
    #[serde(default = "default_query_max_depth")]
    pub max_depth: usize,
    #[serde(default)]
    pub offset: Option<usize>,
    #[serde(default = "default_query_limit")]
    pub limit: usize,
    /// Exclude entities located in test files
    #[serde(default)]
    pub exclude_tests: Option<bool>,
    /// Keep only entities under this directory prefix
    #[serde(default)]
    pub directory_prefix: Option<String>,
    /// Comma-separated exact file paths to exclude
    #[serde(default)]
    pub excluded_files: Option<String>,
    /// Keep only relations in these coarse domains (`call`, `dependency`,
    /// `structural`, `reference`, `template`, `other`).
    #[serde(default)]
    pub domains: Option<String>,
    /// Whether relations pointing outside the project are kept (default false).
    #[serde(default)]
    pub include_external: bool,
}

/// Query parameters for call chain direction queries
#[derive(Debug, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CallChainDirectionParams {
    /// Traversal direction: `forward` (callees) or `backward` (callers).
    #[serde(default = "default_direction")]
    pub direction: String,
    /// Maximum traversal depth (must be at least 1; clamped by project config).
    #[serde(default = "default_query_max_depth")]
    pub max_depth: usize,
    #[serde(default)]
    pub offset: Option<usize>,
    #[serde(default = "default_query_limit")]
    pub limit: usize,
    /// Exclude entities located in test files
    #[serde(default)]
    pub exclude_tests: Option<bool>,
    /// Keep only entities under this directory prefix
    #[serde(default)]
    pub directory_prefix: Option<String>,
    /// Comma-separated exact file paths to exclude
    #[serde(default)]
    pub excluded_files: Option<String>,
    /// Keep only relations in these coarse domains (`call`, `dependency`,
    /// `structural`, `reference`, `template`, `other`).
    #[serde(default)]
    pub domains: Option<String>,
    /// Whether relations pointing outside the project are kept (default false).
    #[serde(default)]
    pub include_external: bool,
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
    pub success: bool,
    pub relation_epoch: i64,
    /// Per-classification counts
    pub stats: std::collections::HashMap<String, usize>,
    /// Total number of classified relations
    pub total: usize,
}

/// Classification detail response: the relations plus the count returned.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ClassificationRelationsResponse {
    pub success: bool,
    pub relation_epoch: i64,
    pub relations: Vec<ClassificationRelation>,
    /// Number of relations in this response (the backend returns at most
    /// the requested limit without a pre-pagination total).
    pub returned: usize,
}

/// One resolved relation in an external-call classification detail view.
///
/// This is a deliberate projection of the indexer's `ResolvedRelation`: only
/// fields that a console can render are part of the wire contract, so adding
/// an internal field cannot silently change the HTTP response.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ClassificationRelation {
    /// Numeric entity id of the caller.
    pub caller_id: u64,
    /// Stable symbol id of the caller, falling back to `entity:<id>`.
    pub caller_stable_id: String,
    /// Caller name, or `Unknown` when the snapshot has no function record.
    pub caller_name: String,
    /// File that contains the call site.
    pub caller_file_path: String,
    /// Numeric entity id of the callee, absent for external references.
    pub callee_id: Option<u64>,
    /// Callee name as extracted or resolved.
    pub callee_name: String,
    /// Wire name of the relation type, e.g. `call.method`.
    pub relation_type: String,
    /// Canonical classification label: stdlib, external, dev, local, unknown.
    pub classification: String,
    /// Library, package or raw target carried by the classification, if any.
    pub external_target: Option<String>,
    pub is_external: bool,
    /// Zero-indexed row of the call site.
    pub call_row: usize,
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
    /// Project ID to search within
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<i64>,
    /// Project root path
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_path: Option<String>,
    /// Maximum number of results
    #[serde(default = "default_entity_search_limit")]
    pub limit: usize,
    /// Filter by entity kind or comma-separated kinds (e.g. `function` or `function,method`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind_filter: Option<String>,
}

/// Entity search result
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct EntitySearchResult {
    pub id: i64,
    /// Stable symbol ID from the relation snapshot symbol key, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stable_symbol_id: Option<String>,
    pub name: String,
    pub kind: String,
    pub file_id: i64,
    /// Project-relative file path resolved from `file_id`. `None` when the
    /// file row is missing, so callers without a second lookup stay actionable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    /// Zero-based start row in the source file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub span_start_row: Option<i64>,
    /// Zero-based end row in the source file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub span_end_row: Option<i64>,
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
    pub success: bool,
    /// Number of results in this response. The metadata backend pages by
    /// limit without a total count, so no pre-pagination total exists.
    pub returned: usize,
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
    20
}

fn default_direction() -> String {
    "forward".to_string()
}

fn default_entity_search_limit() -> usize {
    20
}
