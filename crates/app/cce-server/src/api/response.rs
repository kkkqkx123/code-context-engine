//! Unified API response envelope
//!
//! Replaces the per-handler `XxxApiResponse` untagged enums with a single
//! generic envelope: `ApiResult::Error(ErrorResponse)` on failure and
//! `ApiResult::Success(payload)` on success. Error codes are mapped to HTTP
//! status codes in one place instead of being duplicated in every handler.

use axum::{Json, http::StatusCode, response::IntoResponse};
use cce_api::models::{ErrorResponse, RelationCapabilityInfo};
use cce_server_shared::services::relation::{RelationServiceError, relation_error_parts};
use cce_types::error_codes;
use serde::Serialize;

/// Unified API result: either an error payload or a success payload.
///
/// Serializes as `ErrorResponse` or the success type directly (untagged),
/// and maps error codes to HTTP status codes.
#[derive(Serialize)]
#[serde(untagged)]
pub enum ApiResult<T: Serialize> {
    /// Error payload with an API error code
    Error(ErrorResponse),
    /// Successful response payload
    Success(T),
}

impl<T: Serialize> IntoResponse for ApiResult<T> {
    fn into_response(self) -> axum::response::Response {
        match self {
            ApiResult::Error(err) => {
                let status = status_for_code(&err.error.code);
                (status, Json(err)).into_response()
            }
            ApiResult::Success(resp) => (StatusCode::OK, Json(resp)).into_response(),
        }
    }
}

/// Convert a capability-map payload onto the typed relation info.
///
/// A payload that does not match the wire shape is a server defect, so it
/// surfaces as an internal error instead of being silently dropped.
pub fn convert_relation_info(
    value: Option<serde_json::Value>,
) -> Result<Option<RelationCapabilityInfo>, ErrorResponse> {
    match value {
        None => Ok(None),
        Some(value) => serde_json::from_value(value).map(Some).map_err(|error| {
            ErrorResponse::new(
                error_codes::INTERNAL_ERROR,
                format!("invalid relation capability payload: {error}"),
            )
        }),
    }
}

/// Map a relation service failure onto the HTTP error contract.
///
/// Availability stays a transport concern: the service reports the runtime
/// state, the HTTP surface renders it as `503`.
pub fn relation_error(error: RelationServiceError) -> ErrorResponse {
    let parts = relation_error_parts(&error);
    let mut response = ErrorResponse::new(parts.code, parts.message);
    response.error.details = parts.details.map(Box::new);
    response.error.hint = parts.hint;
    response
}

/// Map an API error code to an HTTP status code.
///
/// Every code in the shared table maps to a deliberate status; only a code
/// outside the table falls through to 500.
fn status_for_code(code: &str) -> StatusCode {
    match code {
        error_codes::INVALID_REQUEST | error_codes::INVALID_INPUT | error_codes::PARSE_ERROR => {
            StatusCode::BAD_REQUEST
        }
        error_codes::ENTITY_NOT_FOUND => StatusCode::NOT_FOUND,
        error_codes::TOOL_DISABLED => StatusCode::FORBIDDEN,
        error_codes::CONFLICT | error_codes::AMBIGUOUS_SYMBOL => StatusCode::CONFLICT,
        error_codes::NOT_IMPLEMENTED => StatusCode::NOT_IMPLEMENTED,
        error_codes::BUDGET_EXHAUSTED => StatusCode::TOO_MANY_REQUESTS,
        error_codes::SERVICE_UNAVAILABLE
        | error_codes::INDEX_NOT_INITIALIZED
        | error_codes::STORAGE_ERROR => StatusCode::SERVICE_UNAVAILABLE,
        error_codes::QUERY_ERROR => StatusCode::INTERNAL_SERVER_ERROR,
        error_codes::REQUEST_TIMEOUT => StatusCode::GATEWAY_TIMEOUT,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shared_code_maps_deliberately() {
        assert_eq!(
            status_for_code(error_codes::PARSE_ERROR),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            status_for_code(error_codes::TOOL_DISABLED),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            status_for_code(error_codes::BUDGET_EXHAUSTED),
            StatusCode::TOO_MANY_REQUESTS
        );
        assert_eq!(
            status_for_code(error_codes::INDEX_NOT_INITIALIZED),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            status_for_code(error_codes::STORAGE_ERROR),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            status_for_code(error_codes::QUERY_ERROR),
            StatusCode::INTERNAL_SERVER_ERROR
        );
        assert_eq!(
            status_for_code(error_codes::AMBIGUOUS_SYMBOL),
            StatusCode::CONFLICT
        );
        assert_eq!(
            status_for_code(error_codes::INTERNAL_ERROR),
            StatusCode::INTERNAL_SERVER_ERROR
        );
        assert_eq!(
            status_for_code("UNLISTED"),
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }

    #[test]
    fn ambiguous_seed_is_a_client_rejection() {
        let response = relation_error(RelationServiceError::AmbiguousSeed {
            seed: "run".to_string(),
            candidates: Vec::new(),
        });
        assert_eq!(response.error.code, error_codes::AMBIGUOUS_SYMBOL);
        assert_eq!(status_for_code(&response.error.code), StatusCode::CONFLICT);
    }
}
