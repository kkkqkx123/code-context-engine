use cce_api::models::{
    ErrorResponse, KeywordSearchRequest, KeywordSearchResult, KeywordTermOperator,
};
use cce_server_shared::services::tools::{self, KeywordOperator, KeywordSpec};

use super::keyword_result_from_orch;
use crate::api::SharedContext;
use crate::api::extract::Json;
use crate::api::response::ApiResult;
use axum::extract::State;

#[utoipa::path(
    post, path = "/api/tools/keyword-search", tag = "Tools",
    request_body = KeywordSearchRequest,
    responses(
        (status = 200, body = KeywordSearchResult, description = "Keyword search result"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 500, body = ErrorResponse, description = "Keyword search execution failed")
    )
)]
pub async fn handle_keyword_search(
    State(state): State<SharedContext>,
    Json(request): Json<KeywordSearchRequest>,
) -> ApiResult<KeywordSearchResult> {
    let operator = match request.term_operator {
        KeywordTermOperator::Or => KeywordOperator::Or,
        KeywordTermOperator::And => KeywordOperator::And,
    };
    let limit = request.limit;
    let spec = KeywordSpec {
        query: request.query,
        top_n: request.limit,
        project_id: request.project_id,
        epoch: request.epoch,
        offset: request.offset,
        operator,
    };
    match tools::keyword_search(&state, spec).await {
        Ok(response) => ApiResult::Success(keyword_result_from_orch(response, limit)),
        Err(error) => ApiResult::Error(ErrorResponse::new(error.error_code(), error.to_string())),
    }
}
