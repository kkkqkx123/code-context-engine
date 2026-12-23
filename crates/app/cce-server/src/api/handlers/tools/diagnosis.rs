//! AST diagnosis tool handler
//!
//! Provides syntax error detection based on tree-sitter parsing results.
//! Can locate code format issues such as unclosed brackets, unclosed strings,
//! missing semicolons, etc.

use axum::Json;

use cce_api::models::{DiagnoseApiResponse, DiagnoseRequest, ErrorResponse};
use cce_server_shared::services::tools::{self, DiagnosisSpec};

use super::diagnose_result_from_view;
use crate::api::response::ApiResult;

/// Handle AST diagnosis
///
/// # Endpoint
///
/// `POST /api/tools/diagnose`
#[utoipa::path(
    post, path = "/api/tools/diagnose", tag = "Tools",
    request_body = DiagnoseRequest,
    responses(
        (status = 200, body = DiagnoseApiResponse, description = "Diagnosis result"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 502, body = ErrorResponse, description = "Diagnosis execution failed")
    )
)]
pub async fn handle_diagnose(
    Json(request): Json<DiagnoseRequest>,
) -> ApiResult<DiagnoseApiResponse> {
    let spec = DiagnosisSpec {
        code: request.code,
        language: request.language,
        file_name: request.file_name,
        include_ast: request.include_ast,
    };
    match tools::diagnose(spec) {
        Ok(view) => ApiResult::Success(DiagnoseApiResponse {
            success: true,
            result: Some(diagnose_result_from_view(view)),
            error: None,
        }),
        Err(error) => ApiResult::Error(ErrorResponse::new(error.error_code(), error.to_string())),
    }
}
