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
    /// A graph-wide analysis exceeded its scan budget and was refused.
    #[error("graph analysis budget exhausted: {resource} needs {required}, limit is {limit}")]
    BudgetExhausted {
        resource: String,
        limit: usize,
        required: usize,
    },
}

impl From<EngineError> for RelationServiceError {
    fn from(error: EngineError) -> Self {
        Self::Execution(error.to_string())
    }
}

pub use cce_api::models::SymbolCandidate;

/// Transport-neutral rendering of a relation service failure.
#[derive(Debug, Clone)]
pub struct RelationErrorParts {
    pub code: &'static str,
    pub message: String,
    pub details: Option<serde_json::Value>,
    pub hint: Option<String>,
}

/// Render a relation service failure into transport-neutral error parts.
///
/// Returns a `RelationErrorParts` record (`code`, `message`, optional native
/// JSON `details`, optional `hint`). Both the HTTP and MCP surfaces use this
/// mapping so a given variant carries the same code on every transport. The
/// values come from the core error code table; `details` is a native JSON value
/// (for example the candidate array for an ambiguous seed) and `hint` carries
/// human remediation guidance.
pub fn relation_error_parts(error: &RelationServiceError) -> RelationErrorParts {
    use cce_types::error_codes;

    let plain = |code, message: String| RelationErrorParts {
        code,
        message,
        details: None,
        hint: None,
    };
    match error {
        RelationServiceError::InvalidInput(message) => {
            plain(error_codes::INVALID_REQUEST, message.clone())
        }
        RelationServiceError::Project(message) => RelationErrorParts {
            hint: Some("Project runtime could not be loaded; check project configuration and retry.".to_string()),
            ..plain(error_codes::SERVICE_UNAVAILABLE, message.clone())
        },
        RelationServiceError::Execution(message) => {
            plain(error_codes::QUERY_ERROR, message.clone())
        }
        RelationServiceError::BudgetExhausted {
            resource,
            limit,
            required,
        } => RelationErrorParts {
            details: Some(serde_json::json!({
                "resource": resource,
                "limit": limit,
                "required": required,
            })),
            hint: Some(
                "Raise the relation scan budget or query the unfiltered projection backed by the \
                 published analysis snapshot; partial results are never returned."
                    .to_string(),
            ),
            ..plain(error_codes::BUDGET_EXHAUSTED, error.to_string())
        },
        RelationServiceError::UnknownSeed(seed) => RelationErrorParts {
            hint: Some(
                "Seed must be a stable symbol ID (sym_…), 'path/to/file#name', '#name', or a bare symbol name."
                    .to_string(),
            ),
            ..plain(
                error_codes::ENTITY_NOT_FOUND,
                format!("Unknown symbol seed: {seed}"),
            )
        },
        RelationServiceError::AmbiguousSeed { seed, candidates } => RelationErrorParts {
            details: serde_json::to_value(candidates).ok(),
            hint: Some("Retry with one of the candidate stable IDs in details.".to_string()),
            ..plain(
                error_codes::AMBIGUOUS_SYMBOL,
                format!(
                    "Symbol seed '{seed}' matches {} entities; pass one of the candidate stable IDs",
                    candidates.len()
                ),
            )
        },
        RelationServiceError::Unavailable { state, epoch } => plain(
            error_codes::SERVICE_UNAVAILABLE,
            format!("Relation index not available: {state:?}, epoch: {epoch}"),
        ),
        RelationServiceError::ContractUnavailable { epoch } => plain(
            error_codes::SERVICE_UNAVAILABLE,
            format!(
                "Contract graph not available for the served generation (epoch {epoch}); \
                 run a full index to publish it"
            ),
        ),
        RelationServiceError::UnknownContractNode { id } => RelationErrorParts {
            hint: Some(
                "Pass a contract node id returned by the contract node listing endpoint."
                    .to_string(),
            ),
            ..plain(
                error_codes::ENTITY_NOT_FOUND,
                format!("Unknown contract node: {id}"),
            )
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_exhausted_maps_to_explicit_error_code() {
        let parts = relation_error_parts(&RelationServiceError::BudgetExhausted {
            resource: "shards".to_string(),
            limit: 64,
            required: 178,
        });
        assert_eq!(parts.code, cce_types::error_codes::BUDGET_EXHAUSTED);
        let details = parts.details.expect("budget error carries details");
        assert_eq!(details["resource"], "shards");
        assert_eq!(details["limit"], 64);
        assert_eq!(details["required"], 178);
        assert!(parts.hint.is_some());
    }
}
