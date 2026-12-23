//! Compression tool handler
//!
//! Provides semantic compression for files inside a registered project root.
//! Paths on the wire are project-relative and sandbox-checked in the shared
//! service before touching disk.

use cce_api::models::{
    BatchCompressFailure, BatchCompressRequest, BatchCompressResponse, BatchCompressSuccess,
    CompressRequest, CompressResult, ErrorResponse,
};
use cce_server_shared::services::tools::{self, BatchCompressSpec, CompressSpec};

use crate::api::extract::Json;
use crate::api::response::ApiResult;
use axum::extract::State;
use cce_server_shared::context::SharedContext;

fn to_compress_result(
    response: cce_orchestrator::CompressionResponse,
) -> Result<CompressResult, ErrorResponse> {
    let entities = match response.entities {
        Some(value) => Some(serde_json::to_value(value).map_err(|error| {
            ErrorResponse::new(
                cce_types::error_codes::INTERNAL_ERROR,
                format!("failed to serialize compressed entities: {error}"),
            )
        })?),
        None => None,
    };
    let groups = match response.groups {
        Some(value) => Some(serde_json::to_value(value).map_err(|error| {
            ErrorResponse::new(
                cce_types::error_codes::INTERNAL_ERROR,
                format!("failed to serialize compressed groups: {error}"),
            )
        })?),
        None => None,
    };
    Ok(CompressResult {
        file_path: response.file_path,
        language: response.language,
        file_hash: response.file_hash,
        from_cache: response.from_cache,
        entities,
        groups,
        semantic_text: response.semantic_text,
    })
}

/// Handle single file compression
///
/// # Endpoint
///
/// `POST /api/tools/compress`
#[utoipa::path(
    post, path = "/api/tools/compress", tag = "Tools",
    request_body = CompressRequest,
    responses(
        (status = 200, body = CompressResult, description = "Compression result"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Project not found"),
        (status = 500, body = ErrorResponse, description = "Compression execution failed")
    )
)]
pub async fn handle_compress(
    State(state): State<SharedContext>,
    Json(request): Json<CompressRequest>,
) -> ApiResult<CompressResult> {
    let spec = CompressSpec {
        project_id: request.project_id,
        file_path: request.file_path,
        include_entities: request.include_entities,
        include_groups: request.include_groups,
    };
    match tools::compress(&state, spec).await {
        Ok(response) => match to_compress_result(response) {
            Ok(result) => ApiResult::Success(result),
            Err(error) => ApiResult::Error(error),
        },
        Err(error) => ApiResult::Error(ErrorResponse::new(error.error_code(), error.to_string())),
    }
}

/// Handle batch file compression
///
/// Batch semantics keep per-file failures in-band with structured error
/// details; invalid batch-level parameters return a non-200 error envelope.
///
/// # Endpoint
///
/// `POST /api/tools/compress/batch`
#[utoipa::path(
    post, path = "/api/tools/compress/batch", tag = "Tools",
    request_body = BatchCompressRequest,
    responses(
        (status = 200, body = BatchCompressResponse, description = "Batch compression result, per-file errors reported in-band"),
        (status = 400, body = ErrorResponse, description = "Invalid batch request"),
        (status = 404, body = ErrorResponse, description = "Project not found")
    )
)]
pub async fn handle_compress_batch(
    State(state): State<SharedContext>,
    Json(request): Json<BatchCompressRequest>,
) -> ApiResult<BatchCompressResponse> {
    let result = match tools::compress_batch(
        &state,
        BatchCompressSpec {
            project_id: request.project_id,
            file_paths: request.file_paths,
            include_entities: request.include_entities.unwrap_or(false),
            include_groups: request.include_groups.unwrap_or(false),
            max_concurrency: request.max_concurrency,
        },
    )
    .await
    {
        Ok(result) => result,
        Err(error) => {
            return ApiResult::Error(ErrorResponse::new(error.error_code(), error.to_string()));
        }
    };

    let mut successes = Vec::with_capacity(result.successes.len());
    for (path, response) in result.successes {
        match to_compress_result(response) {
            Ok(result) => successes.push(BatchCompressSuccess { path, result }),
            Err(error) => {
                return ApiResult::Error(error);
            }
        }
    }
    ApiResult::Success(BatchCompressResponse {
        successes,
        failures: result
            .failures
            .into_iter()
            .map(|(path, error)| BatchCompressFailure {
                path,
                error: ErrorResponse::new(error.error_code(), error.to_string()).error,
            })
            .collect(),
    })
}
