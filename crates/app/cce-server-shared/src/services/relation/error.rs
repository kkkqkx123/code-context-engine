//! Relation service error types.

use crate::engine::EngineError;
use crate::runtime::RelationRuntimeState;

#[derive(Debug, thiserror::Error)]
pub enum RelationServiceError {
    /// A wire value or query parameter is not acceptable.
    #[error("invalid request: {0}")]
    InvalidInput(String),
    /// The project could not be loaded from the registry.
    #[error("failed to load project: {0}")]
    Project(String),
    /// The seed matched no entity.
    #[error("unknown symbol seed: {0}")]
    UnknownSeed(String),
    /// The seed matched several entities.
    #[error("symbol seed '{seed}' is ambiguous; pass one of the candidate stable IDs")]
    AmbiguousSeed {
        seed: String,
        candidates: Vec<SymbolCandidate>,
    },
    /// The relation runtime cannot serve queries in its current state.
    #[error("relation index not available: {state:?}, epoch: {epoch}")]
    Unavailable {
        state: RelationRuntimeState,
        epoch: i64,
    },
    /// The served generation carries no contract graph.
    #[error("contract graph not available: epoch {epoch}")]
    ContractUnavailable { epoch: i64 },
    /// The contract node id does not exist in the served generation.
    #[error("unknown contract node: {id}")]
    UnknownContractNode { id: String },
    /// The underlying relation query failed.
    #[error("{0}")]
    Execution(String),
}

impl From<EngineError> for RelationServiceError {
    fn from(error: EngineError) -> Self {
        Self::Execution(error.to_string())
    }
}

/// A candidate shown to the caller when a seed is ambiguous. Carries the stable
/// id the client must retry with.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SymbolCandidate {
    pub stable_id: String,
    pub file_path: String,
    pub scoped_name: String,
    pub kind: String,
}

/// Render a relation service failure into transport-neutral error parts.
///
/// Returns `(code, message, details)`. Both the HTTP and MCP surfaces use this
/// mapping so a given variant carries the same code on every transport. The
/// values come from the core error code table; `details` is an opaque,
/// machine-readable payload the caller may act on (for example candidate
/// stable IDs for an ambiguous seed).
pub fn relation_error_parts(
    error: &RelationServiceError,
) -> (&'static str, String, Option<String>) {
    use cce_types::error_codes;

    match error {
        RelationServiceError::InvalidInput(message) => {
            (error_codes::INVALID_REQUEST, message.clone(), None)
        }
        RelationServiceError::Project(message) => (
            error_codes::ENTITY_NOT_FOUND,
            message.clone(),
            None,
        ),
        RelationServiceError::Execution(message) => {
            (error_codes::QUERY_ERROR, message.clone(), None)
        }
        RelationServiceError::UnknownSeed(seed) => (
            error_codes::ENTITY_NOT_FOUND,
            format!("Unknown symbol seed: {seed}"),
            Some(
                "Seed must be a stable symbol ID (sym_…), 'path/to/file#name', '#name', or a bare symbol name.".to_string(),
            ),
        ),
        RelationServiceError::AmbiguousSeed { seed, candidates } => (
            error_codes::AMBIGUOUS_SYMBOL,
            format!(
                "Symbol seed '{seed}' matches {} entities; pass one of the candidate stable IDs",
                candidates.len()
            ),
            Some(serde_json::to_string(candidates).unwrap_or_else(|_| "[]".to_string())),
        ),
        RelationServiceError::Unavailable { state, epoch } => (
            error_codes::SERVICE_UNAVAILABLE,
            format!("Relation index not available: {state:?}, epoch: {epoch}"),
            None,
        ),
        RelationServiceError::ContractUnavailable { epoch } => (
            error_codes::SERVICE_UNAVAILABLE,
            format!(
                "Contract graph not available for the served generation (epoch {epoch}); \
                 run a full index to publish it"
            ),
            None,
        ),
        RelationServiceError::UnknownContractNode { id } => (
            error_codes::ENTITY_NOT_FOUND,
            format!("Unknown contract node: {id}"),
            Some(
                "Pass a contract node id returned by the contract node listing endpoint."
                    .to_string(),
            ),
        ),
    }
}
