//! Contract graph query models
//!
//! Response shapes for the read-only contract graph endpoints. Contract nodes
//! and edges are produced by semantic extraction during indexing and published
//! together with the symbol graph, so every payload carries the generation it
//! came from.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::response::RelationCapabilityInfo;
use utoipa::{IntoParams, ToSchema};

/// Default page size for contract listings.
pub const DEFAULT_CONTRACT_LIMIT: usize = 500;

fn default_contract_limit() -> usize {
    DEFAULT_CONTRACT_LIMIT
}

/// One node of the contract graph.
///
/// `kind` is the published node kind (`http_endpoint`, `dto`, `table`,
/// `sql_statement`, `mapper`, ...). `attrs` carries framework details such as
/// the HTTP method or the statement category.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ContractNode {
    pub id: String,
    /// Cross-generation identity used by findings and acknowledgements.
    pub stable_id: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtype: Option<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// Source location (`L<line>`), when the node was extracted from source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_location: Option<String>,
    /// Parent node id, when the node is nested (a field inside a DTO, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attrs: BTreeMap<String, String>,
}

/// Where one edge was derived from.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ContractEvidence {
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// One edge of the contract graph.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ContractEdge {
    pub source: String,
    pub target: String,
    /// Domain-prefixed edge kind (`http.handled_by`, `sql.reads_table`, ...).
    pub kind: String,
    /// `extracted`, `inferred`, or `heuristic`.
    pub confidence: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<ContractEvidence>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attrs: BTreeMap<String, String>,
}

/// A reference the resolver could not bind.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ContractUnresolved {
    /// What the resolver tried to bind (a path, a type name, an SQL id, ...).
    pub subject: String,
    /// Reference family (`route`, `dto`, `table`, `sql`, ...).
    pub kind: String,
    /// Why the reference stayed unbound.
    pub reason: String,
    /// File that produced the reference.
    pub file: String,
}

/// Contract node listing parameters.
#[derive(Debug, Clone, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ContractNodesQuery {
    /// Restrict to one node kind (`http_endpoint`, `dto`, `table`, ...);
    /// empty lists every kind.
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub offset: usize,
    #[serde(default = "default_contract_limit")]
    pub limit: usize,
}

/// Contract neighborhood parameters.
#[derive(Debug, Clone, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ContractNeighborhoodQuery {
    /// Contract node id.
    pub node: String,
    /// Maximum edges returned per direction.
    #[serde(default = "default_contract_limit")]
    pub limit: usize,
}

/// Contract impact parameters.
#[derive(Debug, Clone, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ContractImpactQuery {
    /// Contract node id to start from.
    pub node: String,
    /// Maximum forward reachability depth.
    #[serde(default = "default_contract_depth")]
    pub depth: usize,
}

fn default_contract_depth() -> usize {
    3
}

/// Unresolved reference listing parameters.
#[derive(Debug, Clone, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ContractUnresolvedQuery {
    #[serde(default)]
    pub offset: usize,
    #[serde(default = "default_contract_limit")]
    pub limit: usize,
}

/// Contract node listing response.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GraphContractNodesResponse {
    pub success: bool,
    pub relation_epoch: i64,
    pub nodes: Vec<ContractNode>,
    /// Matching nodes before pagination.
    pub total_nodes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relation_info: Option<RelationCapabilityInfo>,
}

/// Contract neighborhood response.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GraphContractNeighborhoodResponse {
    pub success: bool,
    pub relation_epoch: i64,
    pub node: ContractNode,
    pub outgoing: Vec<ContractEdge>,
    pub incoming: Vec<ContractEdge>,
    /// Whether the per-direction edge limit dropped any edge.
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relation_info: Option<RelationCapabilityInfo>,
}

/// Contract impact response.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GraphContractImpactResponse {
    pub success: bool,
    pub relation_epoch: i64,
    pub start: ContractNode,
    /// Reachable nodes including the start node.
    pub nodes: Vec<ContractNode>,
    /// Whether the node budget stopped the walk early.
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relation_info: Option<RelationCapabilityInfo>,
}

/// Unresolved reference listing response.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GraphContractUnresolvedResponse {
    pub success: bool,
    pub relation_epoch: i64,
    pub unresolved: Vec<ContractUnresolved>,
    pub total: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relation_info: Option<RelationCapabilityInfo>,
}
