//! Retry queue management handlers.
//!
//! Inspection and manual processing of the query retry queues, split out
//! of the health module so queue operations carry their own surface.

use crate::api::extract::Query;
use crate::api::response::ApiResult;
use axum::extract::State;
use cce_api::models::{
    ErrorResponse, RetryQueueClearResponse, RetryQueueDeadClearResponse, RetryQueueDeadEntry,
    RetryQueueDeadResponse, RetryQueueProcessResponse, RetryQueueQuery, RetryQueueStatusResponse,
};
use cce_server_shared::context::SharedContext;
use cce_storage_common::MetadataStorage;
use cce_types::error_codes;

/// GET /api/retry-queue — View retry queue status (aggregated across all projects)
#[utoipa::path(
    get, path = "/api/retry-queue", tag = "Retry Queue",
    params(RetryQueueQuery),
    responses(
        (status = 200, body = RetryQueueStatusResponse, description = "Success"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Resource not found"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_retry_queue_status(
    State(state): State<SharedContext>,
    Query(query): Query<RetryQueueQuery>,
) -> ApiResult<RetryQueueStatusResponse> {
    if let Some(project_id) = query.project_id {
        if let Err(e) = crate::api::validation::validate_project_id(project_id) {
            return ApiResult::Error(ErrorResponse::new(
                error_codes::INVALID_REQUEST,
                format!("Invalid project_id: {}", e),
            ));
        }
        let pending_count = state.engine.retry_queue_len_for_project(project_id).await;
        let dead_count = state
            .engine
            .retry_queue_dead_len_for_project(project_id)
            .await;
        ApiResult::Success(RetryQueueStatusResponse {
            pending_count,
            is_empty: pending_count == 0,
            dead_count,
        })
    } else {
        let pending_count = state.engine.retry_queue_total_len().await;
        let dead_count = state.engine.retry_queue_total_dead_len().await;
        ApiResult::Success(RetryQueueStatusResponse {
            pending_count,
            is_empty: pending_count == 0,
            dead_count,
        })
    }
}

/// POST /api/retry-queue/process — Manually trigger retry queue processing
///
/// Drains all queries that are ready for retry (cooldown expired)
/// and re-executes them. Returns the number of queries re-attempted.
#[utoipa::path(
    post, path = "/api/retry-queue/process", tag = "Retry Queue",
    params(RetryQueueQuery),
    responses(
        (status = 200, body = RetryQueueProcessResponse, description = "Success"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Resource not found"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_retry_queue_process(
    State(state): State<SharedContext>,
    Query(query): Query<RetryQueueQuery>,
) -> ApiResult<RetryQueueProcessResponse> {
    let count = if let Some(project_id) = query.project_id {
        if let Err(e) = crate::api::validation::validate_project_id(project_id) {
            return ApiResult::Error(ErrorResponse::new(
                error_codes::INVALID_REQUEST,
                format!("Invalid project_id: {}", e),
            ));
        }
        match state.engine.process_retry_queue(project_id).await {
            Ok(count) => count,
            Err(e) => {
                return ApiResult::Error(ErrorResponse::new(
                    error_codes::INTERNAL_ERROR,
                    format!("Failed to process retry queue: {}", e),
                ));
            }
        }
    } else {
        let project_ids: Vec<i64> = match state.engine.metadata_store() {
            Some(store) => store
                .projects_all()
                .await
                .map(|records| records.into_iter().map(|r| r.id).collect())
                .unwrap_or_default(),
            None => Vec::new(),
        };
        let mut total = 0usize;
        for project_id in project_ids {
            if let Ok(count) = state.engine.process_retry_queue(project_id).await {
                total += count;
            }
        }
        total
    };
    ApiResult::Success(RetryQueueProcessResponse {
        processed: count,
        message: format!(
            "Retry queue processing complete, {} queries re-attempted",
            count
        ),
    })
}

/// DELETE /api/retry-queue — Clear all retry queues across all projects
#[utoipa::path(
    delete, path = "/api/retry-queue", tag = "Retry Queue",
    params(RetryQueueQuery),
    responses(
        (status = 200, body = RetryQueueClearResponse, description = "Success"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Resource not found"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_retry_queue_clear(
    State(state): State<SharedContext>,
    Query(query): Query<RetryQueueQuery>,
) -> ApiResult<RetryQueueClearResponse> {
    if let Some(project_id) = query.project_id {
        if let Err(e) = crate::api::validation::validate_project_id(project_id) {
            return ApiResult::Error(ErrorResponse::new(
                error_codes::INVALID_REQUEST,
                format!("Invalid project_id: {}", e),
            ));
        }
        let pending = state.engine.retry_queue_len_for_project(project_id).await;
        state.engine.clear_retry_queue_for_project(project_id).await;
        ApiResult::Success(RetryQueueClearResponse {
            cleared: pending,
            message: format!("Retry queue cleared, {} queries discarded", pending),
        })
    } else {
        let pending = state.engine.retry_queue_total_len().await;
        state.engine.clear_all_retry_queues().await;
        ApiResult::Success(RetryQueueClearResponse {
            cleared: pending,
            message: format!("Retry queue cleared, {} queries discarded", pending),
        })
    }
}

/// GET /api/retry-queue/dead — Snapshot of dead-lettered queries
#[utoipa::path(
    get, path = "/api/retry-queue/dead", tag = "Retry Queue",
    params(RetryQueueQuery),
    responses(
        (status = 200, body = RetryQueueDeadResponse, description = "Success"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_retry_queue_dead_list(
    State(state): State<SharedContext>,
    Query(query): Query<RetryQueueQuery>,
) -> ApiResult<RetryQueueDeadResponse> {
    let entries = if let Some(project_id) = query.project_id {
        if let Err(e) = crate::api::validation::validate_project_id(project_id) {
            return ApiResult::Error(ErrorResponse::new(
                error_codes::INVALID_REQUEST,
                format!("Invalid project_id: {}", e),
            ));
        }
        state
            .engine
            .retry_queue_dead_snapshot_for_project(project_id)
            .await
    } else {
        state.engine.retry_queue_dead_snapshot().await
    };
    let dead_count = entries.len();
    ApiResult::Success(RetryQueueDeadResponse {
        dead_count,
        entries: entries
            .into_iter()
            .map(|(query, retry_count)| RetryQueueDeadEntry { query, retry_count })
            .collect(),
    })
}

/// DELETE /api/retry-queue/dead — Discard the dead-letter lists
#[utoipa::path(
    delete, path = "/api/retry-queue/dead", tag = "Retry Queue",
    params(RetryQueueQuery),
    responses(
        (status = 200, body = RetryQueueDeadClearResponse, description = "Success"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_retry_queue_dead_clear(
    State(state): State<SharedContext>,
    Query(query): Query<RetryQueueQuery>,
) -> ApiResult<RetryQueueDeadClearResponse> {
    let cleared = if let Some(project_id) = query.project_id {
        if let Err(e) = crate::api::validation::validate_project_id(project_id) {
            return ApiResult::Error(ErrorResponse::new(
                error_codes::INVALID_REQUEST,
                format!("Invalid project_id: {}", e),
            ));
        }
        state
            .engine
            .clear_retry_queue_dead_for_project(project_id)
            .await
    } else {
        state.engine.clear_all_retry_queue_dead().await
    };
    ApiResult::Success(RetryQueueDeadClearResponse {
        cleared,
        message: format!(
            "Retry queue dead list cleared, {} entries discarded",
            cleared
        ),
    })
}
