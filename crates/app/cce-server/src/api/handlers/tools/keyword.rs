use axum::{Json, extract::State};

use cce_api::models::{
    ErrorResponse, KeywordSearchApiResponse, KeywordSearchRequest, KeywordTermOperator,
};
use cce_server_shared::services::tools::{self, KeywordOperator, KeywordSpec};
use cce_types::error_codes;
use cce_utils::text::is_blank;

use super::keyword_result_from_orch;
use crate::api::SharedContext;
use crate::api::response::ApiResult;
use crate::api::validation;

/// Largest accepted page size for keyword search, matching the search limit.
const MAX_TOP_N: usize = 100;

#[utoipa::path(
    post, path = "/api/tools/keyword-search", tag = "Tools",
    request_body = KeywordSearchRequest,
    responses(
        (status = 200, body = KeywordSearchApiResponse, description = "Keyword search result"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 502, body = ErrorResponse, description = "Keyword search execution failed")
    )
)]
pub async fn handle_keyword_search(
    State(state): State<SharedContext>,
    Json(request): Json<KeywordSearchRequest>,
) -> ApiResult<KeywordSearchApiResponse> {
    if is_blank(&request.query) {
        return ApiResult::Error(ErrorResponse::new(
            error_codes::INVALID_INPUT,
            "The query text cannot be empty",
        ));
    }
    if request.project_id <= 0 {
        return ApiResult::Error(ErrorResponse::new(
            error_codes::INVALID_INPUT,
            "Invalid project_id: must be positive",
        ));
    }
    if let Err(e) = validation::validate_limit(request.top_n, MAX_TOP_N) {
        return ApiResult::Error(ErrorResponse::new(
            error_codes::INVALID_INPUT,
            e.to_string(),
        ));
    }
    let operator = match request.term_operator {
        KeywordTermOperator::Or => KeywordOperator::Or,
        KeywordTermOperator::And => KeywordOperator::And,
    };
    let spec = KeywordSpec {
        query: request.query,
        top_n: request.top_n,
        project_id: request.project_id,
        epoch: request.epoch,
        offset: request.offset,
        operator,
    };
    match tools::keyword_search(&state, spec).await {
        Ok(response) => ApiResult::Success(KeywordSearchApiResponse {
            success: true,
            result: Some(keyword_result_from_orch(response)),
            error: None,
        }),
        Err(error) => ApiResult::Error(ErrorResponse::new(error.error_code(), error.to_string())),
    }
}
