//! Search handlers
//!
//! Thin HTTP transport over the shared `SearchService` request entry points.
//! Query validation, project resolution, spec assembly, execution and response
//! rendering are shared with MCP in `cce_server_shared::services::search`.

use axum::extract::State;
use cce_api::models::{
    AggregatedSearchRequest, ErrorResponse, FileSearchItem, FileSearchRequest, FileSearchResponse,
    PageMeta, SearchRequest, SearchResponse,
};
use cce_server_shared::services::search::{FileSearchSpec, SearchServiceError};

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

/// Handle fuzzy file-path search request.
#[utoipa::path(
    post, path = "/api/search/files", tag = "Search",
    request_body = FileSearchRequest,
    responses(
        (status = 200, body = FileSearchResponse, description = "Success"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Resource not found"),
        (status = 503, body = ErrorResponse, description = "Index unavailable"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_file_search(
    State(state): State<cce_server_shared::context::SharedContext>,
    Json(request): Json<FileSearchRequest>,
) -> ApiResult<FileSearchResponse> {
    if request.project_id <= 0 {
        return ApiResult::Error(
            ErrorResponse::new(
                cce_types::error_codes::INVALID_INPUT,
                "project_id must be positive",
            )
            .with_field("project_id"),
        );
    }
    if request.query.trim().is_empty() {
        return ApiResult::Error(
            ErrorResponse::new(
                cce_types::error_codes::INVALID_INPUT,
                "query must not be empty",
            )
            .with_field("query"),
        );
    }
    if request.limit == 0 || request.limit > cce_api::models::MAX_SEARCH_LIMIT {
        return ApiResult::Error(
            ErrorResponse::new(
                cce_types::error_codes::INVALID_INPUT,
                format!(
                    "limit must be between 1 and {}",
                    cce_api::models::MAX_SEARCH_LIMIT
                ),
            )
            .with_field("limit"),
        );
    }
    let service = cce_server_shared::services::search::SearchService::new(&state);
    let mut exclude_content_types = Vec::with_capacity(request.exclude_content_types.len());
    for raw in &request.exclude_content_types {
        match cce_server_shared::services::search::SearchService::parse_exclude_content_type(raw) {
            Ok(parsed) => exclude_content_types.push(parsed),
            Err(error) => return ApiResult::Error(service_error(error)),
        }
    }
    let limit = request.limit;
    let spec = FileSearchSpec {
        query: request.query,
        limit,
        detail: request.detail,
        directory_prefix: request.directory_prefix,
        exclude_content_types,
        include_patterns: request.include_patterns,
        exclude_patterns: request.exclude_patterns,
    };
    match service.run_file_search(request.project_id, spec).await {
        Ok(outcome) => {
            let returned = outcome.items.len();
            ApiResult::Success(FileSearchResponse {
                page: PageMeta::unknown(returned, limit),
                items: outcome
                    .items
                    .into_iter()
                    .map(|item| FileSearchItem {
                        path: item.path,
                        size_bytes: item.size_bytes,
                        line_count: item.line_count,
                    })
                    .collect(),
            })
        }
        Err(error) => ApiResult::Error(service_error(error)),
    }
}
