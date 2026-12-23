//! Symbol lookup tool handlers
//!
//! Provides LSP-like functionality using the internal relation index:
//! - Find all references to a symbol
//! - Get all symbols in a file
//! - Jump to the definition of a symbol
//!
//! Successes carry the result in the `result` field plus `relation_info`;
//! failures use the shared error envelope so availability and execution
//! failures classify identically to the graph endpoints.

use axum::{Json, extract::State};

use super::{
    find_refs_result_from_orch, get_symbols_result_from_orch, goto_definition_result_from_orch,
};
use cce_api::models::ErrorResponse;
use cce_server_shared::services::tools;
use cce_server_shared::services::tools::ToolAnswer;

use crate::api::SharedContext;
use crate::api::response::{ApiResult, convert_relation_info};

/// Map a tool answer onto either the mapped payload with its capability map
/// or the shared error envelope.
fn resolve_answer<T, U>(
    answer: ToolAnswer<T>,
    map: impl FnOnce(T) -> U,
) -> Result<(U, Option<serde_json::Value>), ErrorResponse> {
    let ToolAnswer {
        result,
        relation_info,
    } = answer;
    match result {
        Ok(value) => Ok((map(value), relation_info)),
        Err(failure) => Err(ErrorResponse::new(failure.code, failure.message)),
    }
}

// ============================================================================
// Find References
// ============================================================================

/// Handle find references
///
/// # Endpoint
///
/// `POST /api/tools/references`
#[utoipa::path(
    post, path = "/api/tools/references", tag = "Tools",
    request_body = cce_api::models::FindReferencesRequest,
    responses(
        (status = 200, body = cce_api::models::FindReferencesResponse, description = "References result"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 502, body = ErrorResponse, description = "References execution failed"),
        (status = 503, body = ErrorResponse, description = "Relation index unavailable")
    )
)]
pub async fn handle_find_references(
    State(state): State<SharedContext>,
    Json(request): Json<cce_api::models::FindReferencesRequest>,
) -> ApiResult<cce_api::models::FindReferencesResponse> {
    let answer = tools::find_references(
        &state,
        request.project_id,
        cce_orchestrator::FindReferencesRequest {
            path: request.path,
            line: request.line,
            column: request.column,
            symbol: request.symbol,
            context_lines: request.context_lines,
            include_snippet: request.include_snippet,
            include_entity_info: request.include_entity_info,
        },
    )
    .await;
    match resolve_answer(answer, find_refs_result_from_orch) {
        Ok((result, relation_info)) => match convert_relation_info(relation_info) {
            Ok(relation_info) => ApiResult::Success(cce_api::models::FindReferencesResponse {
                success: true,
                result: Some(result),
                error: None,
                relation_info,
            }),
            Err(error) => ApiResult::Error(error),
        },
        Err(error) => ApiResult::Error(error),
    }
}

// ============================================================================
// Get Symbols
// ============================================================================

/// Handle get symbols
///
/// # Endpoint
///
/// `POST /api/tools/symbols`
#[utoipa::path(
    post, path = "/api/tools/symbols", tag = "Tools",
    request_body = cce_api::models::GetSymbolsRequest,
    responses(
        (status = 200, body = cce_api::models::GetSymbolsResponse, description = "Symbols result"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 502, body = ErrorResponse, description = "Symbols execution failed"),
        (status = 503, body = ErrorResponse, description = "Relation index unavailable")
    )
)]
pub async fn handle_get_symbols(
    State(state): State<SharedContext>,
    Json(request): Json<cce_api::models::GetSymbolsRequest>,
) -> ApiResult<cce_api::models::GetSymbolsResponse> {
    let answer = tools::get_symbols(
        &state,
        request.project_id,
        cce_orchestrator::GetSymbolsRequest {
            paths: request.paths,
        },
    )
    .await;
    match resolve_answer(answer, get_symbols_result_from_orch) {
        Ok((result, relation_info)) => match convert_relation_info(relation_info) {
            Ok(relation_info) => ApiResult::Success(cce_api::models::GetSymbolsResponse {
                success: true,
                result: Some(result),
                error: None,
                relation_info,
            }),
            Err(error) => ApiResult::Error(error),
        },
        Err(error) => ApiResult::Error(error),
    }
}

// ============================================================================
// Goto Definition
// ============================================================================

/// Handle goto definition
///
/// # Endpoint
///
/// `POST /api/tools/definition`
#[utoipa::path(
    post, path = "/api/tools/definition", tag = "Tools",
    request_body = cce_api::models::GotoDefinitionRequest,
    responses(
        (status = 200, body = cce_api::models::GotoDefinitionResponse, description = "Definition result"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 502, body = ErrorResponse, description = "Definition execution failed"),
        (status = 503, body = ErrorResponse, description = "Relation index unavailable")
    )
)]
pub async fn handle_goto_definition(
    State(state): State<SharedContext>,
    Json(request): Json<cce_api::models::GotoDefinitionRequest>,
) -> ApiResult<cce_api::models::GotoDefinitionResponse> {
    let answer = tools::goto_definition(
        &state,
        request.project_id,
        cce_orchestrator::GotoDefinitionRequest {
            path: request.path,
            line: request.line,
            column: request.column,
            symbol: request.symbol,
            include_body: request.include_body,
        },
    )
    .await;
    match resolve_answer(answer, goto_definition_result_from_orch) {
        Ok((result, relation_info)) => match convert_relation_info(relation_info) {
            Ok(relation_info) => ApiResult::Success(cce_api::models::GotoDefinitionResponse {
                success: true,
                result: Some(result),
                error: None,
                relation_info,
            }),
            Err(error) => ApiResult::Error(error),
        },
        Err(error) => ApiResult::Error(error),
    }
}
