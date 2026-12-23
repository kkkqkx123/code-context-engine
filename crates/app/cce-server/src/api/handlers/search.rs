//! Search handlers
//!
//! Thin HTTP transport over the shared `SearchService` request entry points.
//! Query validation, project resolution, spec assembly, execution and response
//! rendering are shared with MCP in `cce_server_shared::services::search`.

use axum::extract::State;
use cce_api::models::{AggregatedSearchRequest, ErrorResponse, SearchRequest, SearchResponse};
use cce_server_shared::services::search::SearchServiceError;

use crate::api::extract::Json;
use crate::api::response::ApiResult;

/// Unified response type for search handlers
pub type SearchApiResponse = ApiResult<SearchResponse>;

fn service_error(error: SearchServiceError) -> ErrorResponse {
    ErrorResponse::new(error.error_code(), error.to_string())
}

/// Handle search request
#[utoipa::path(
    post, path = "/api/search", tag = "Search",
    request_body = SearchRequest,
    responses(
        (status = 200, body = SearchResponse, description = "Success"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Resource not found"),
        (status = 503, body = ErrorResponse, description = "Index unavailable"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_search(
    State(state): State<cce_server_shared::context::SharedContext>,
    Json(request): Json<SearchRequest>,
) -> SearchApiResponse {
    let service = cce_server_shared::services::search::SearchService::new(&state);
    match service.execute_single_request(request).await {
        Ok(response) => SearchApiResponse::Success(response),
        Err(error) => {
            if error.error_code() != cce_types::error_codes::INVALID_INPUT
                && error.error_code() != cce_types::error_codes::INVALID_REQUEST
            {
                tracing::error!("Search failed: {error}");
            }
            SearchApiResponse::Error(service_error(error))
        }
    }
}

/// Handle aggregated search request (multi-query with parallel retrieval)
#[utoipa::path(
    post, path = "/api/search/aggregated", tag = "Search",
    request_body = AggregatedSearchRequest,
    responses(
        (status = 200, body = SearchResponse, description = "Success"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Resource not found"),
        (status = 503, body = ErrorResponse, description = "Index unavailable"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_aggregated_search(
    State(state): State<cce_server_shared::context::SharedContext>,
    Json(request): Json<AggregatedSearchRequest>,
) -> SearchApiResponse {
    let service = cce_server_shared::services::search::SearchService::new(&state);
    match service.execute_aggregated_request(request).await {
        Ok(response) => SearchApiResponse::Success(response),
        Err(error) => {
            if error.error_code() != cce_types::error_codes::INVALID_INPUT
                && error.error_code() != cce_types::error_codes::INVALID_REQUEST
            {
                tracing::error!("Aggregated search failed: {error}");
            }
            SearchApiResponse::Error(service_error(error))
        }
    }
}
