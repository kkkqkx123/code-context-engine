//! Project file read and outline handlers.
//!
//! Both endpoints are project-scoped reads over the shared tools service:
//! a bounded line window and the snapshot symbol skeleton of one file.

use cce_api::models::{
    ErrorResponse, FileOutlineQuery, FileOutlineResponse, ReadFileQuery, ReadFileResponse,
};
use cce_server_shared::context::SharedContext;
use cce_server_shared::services::tools;

use crate::api::extract::{Path, Query as QueryParams};
use crate::api::response::ApiResult;
use axum::extract::State;

/// Handle bounded file read request.
#[utoipa::path(
    get, path = "/api/project/{project_id}/file/content", tag = "Tools",
    params(ReadFileQuery, ("project_id" = i64, Path, description = "Project id")),
    responses(
        (status = 200, body = ReadFileResponse, description = "File window"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Project or file not found"),
        (status = 500, body = ErrorResponse, description = "Read execution failed")
    )
)]
pub async fn handle_read_file(
    State(state): State<SharedContext>,
    Path(project_id): Path<i64>,
    QueryParams(params): QueryParams<ReadFileQuery>,
) -> ApiResult<ReadFileResponse> {
    match tools::read_file(
        &state,
        project_id,
        &params.path,
        params.start_line,
        params.limit,
    )
    .await
    {
        Ok(view) => ApiResult::Success(ReadFileResponse {
            path: view.path,
            start_line: view.start_line,
            end_line: view.end_line,
            total_lines: view.total_lines,
            lines: view.lines,
            truncated: view.truncated,
        }),
        Err(error) => ApiResult::Error(ErrorResponse::new(error.error_code(), error.to_string())),
    }
}

/// Handle single-file symbol outline request.
#[utoipa::path(
    get, path = "/api/project/{project_id}/file/outline", tag = "Tools",
    params(FileOutlineQuery, ("project_id" = i64, Path, description = "Project id")),
    responses(
        (status = 200, body = FileOutlineResponse, description = "File outline"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Project or file not found"),
        (status = 503, body = ErrorResponse, description = "Relation index unavailable"),
        (status = 500, body = ErrorResponse, description = "Outline execution failed")
    )
)]
pub async fn handle_file_outline(
    State(state): State<SharedContext>,
    Path(project_id): Path<i64>,
    QueryParams(params): QueryParams<FileOutlineQuery>,
) -> ApiResult<FileOutlineResponse> {
    match tools::file_outline(&state, project_id, &params.path).await {
        Ok((total_lines, symbols)) => ApiResult::Success(FileOutlineResponse {
            path: params.path,
            total_lines,
            symbols,
        }),
        Err(error) => ApiResult::Error(ErrorResponse::new(error.error_code(), error.to_string())),
    }
}
