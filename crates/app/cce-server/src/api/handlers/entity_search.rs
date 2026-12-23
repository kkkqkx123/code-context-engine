//! Entity search handler (portable substring syntax)
//!
//! Provides full-text search for entity names and signatures through the
//! shared metadata contract; the local backend may additionally accept FTS5
//! syntax, but that enhancement is not portable.

use axum::{Json, extract::State};

use cce_api::models::{
    EntitySearchRequest, EntitySearchResponse, EntitySearchResult, ErrorResponse,
};
use cce_types::error_codes;

use cce_utils::text::is_blank;

use crate::api::response::ApiResult;
use crate::api::validation;
use cce_server_shared::services::project;
use cce_storage_common::MetadataStorage;

/// Unified response type for entity search handler
pub type EntitySearchApiResponse = ApiResult<EntitySearchResponse>;

/// Handle entity search request using FTS5
///
/// # Endpoint
///
/// `POST /api/entities/search`
///
/// # Query Syntax
///
/// The shared contract accepts space-separated substring terms combined with
/// AND across `name`, `signature` and `scoped_name`; at most 8 terms are used
/// and an empty query returns no rows. Result order is backend-defined.
///
/// FTS5-only syntax (`auth*`, `"exact phrase"`, `AND`/`OR`/`NOT`, `name:main`)
/// is a local-backend enhancement and is not portable across backends. Do not
/// rely on it when the PostgreSQL branch may serve the request.
///
/// # Examples
///
/// ```json
/// {
///   "query": "auth login",
///   "project_id": 1,
///   "limit": 20
/// }
/// ```
#[axum::debug_handler]
#[utoipa::path(
    post, path = "/api/entities/search", tag = "Search",
    request_body = EntitySearchRequest,
    responses(
        (status = 200, body = EntitySearchResponse, description = "Success"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Resource not found"),
        (status = 503, body = ErrorResponse, description = "Index unavailable"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_entity_search(
    State(state): State<cce_server_shared::context::SharedContext>,
    Json(request): Json<EntitySearchRequest>,
) -> EntitySearchApiResponse {
    let start = std::time::Instant::now();

    // Validate query
    if is_blank(&request.query) {
        return EntitySearchApiResponse::Error(ErrorResponse::new(
            error_codes::INVALID_REQUEST,
            "Search query cannot be empty",
        ));
    }

    if let Err(e) = validation::validate_limit(request.limit, 100) {
        return EntitySearchApiResponse::Error(ErrorResponse::new(
            error_codes::INVALID_INPUT,
            e.to_string(),
        ));
    }

    // Resolve project ID from either project_id or project_path
    let project_id = match project::resolve_project_id(
        request.project_id,
        request.project_path.as_deref(),
        &state,
    )
    .await
    {
        Ok(id) => id,
        Err(e) => {
            return EntitySearchApiResponse::Error(ErrorResponse::new(
                error_codes::INVALID_INPUT,
                e.to_string(),
            ));
        }
    };

    // When a kind filter is present the database fetch is widened before
    // filtering so ranking is preserved and the requested limit stays
    // meaningful instead of filtering an already truncated page.
    let db_limit = if request.kind_filter.is_some() {
        request.limit.saturating_mul(5).max(request.limit).max(100)
    } else {
        request.limit
    };
    let service = cce_server_shared::services::search::SearchService::new(&state);
    let results = match service
        .run_entity_search(project_id, &request.query, db_limit as i64)
        .await
    {
        Ok(records) => records,
        Err(e) => {
            tracing::error!("FTS5 search failed: {}", e);
            return EntitySearchApiResponse::Error(ErrorResponse::new(
                e.error_code(),
                format!("Search failed: {}", e),
            ));
        }
    };

    // Apply kind filter if specified
    let filtered_results = if let Some(ref kind_filter) = request.kind_filter {
        results
            .into_iter()
            .filter(|r| r.kind == *kind_filter)
            .take(request.limit)
            .collect::<Vec<_>>()
    } else {
        results
    };

    // Resolve project-relative paths for the surviving hits. File mapping
    // stays a direct lookup; relevance itself comes from the coordinator.
    let file_ids: Vec<i64> = filtered_results
        .iter()
        .map(|record| record.file_id)
        .collect();
    let file_paths: std::collections::HashMap<i64, String> = match state.engine.metadata_store() {
        Some(store) => store
            .files_by_ids(project_id, &file_ids)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|file| (file.id, file.path))
            .collect(),
        None => std::collections::HashMap::new(),
    };
    // Convert to response format
    let items: Vec<EntitySearchResult> = filtered_results
        .into_iter()
        .map(|record| {
            // Resolve the project-relative path so the hit is directly
            // actionable without a second file lookup.
            let file_path = file_paths.get(&record.file_id).cloned();
            EntitySearchResult {
                id: record.id,
                name: record.name,
                kind: record.kind,
                file_id: record.file_id,
                file_path,
                signature: record.signature,
                span_start_row: record.span_start_row,
                span_end_row: record.span_end_row,
                depth: record.depth,
                parent_id: record.parent_id,
                project_id: record.project_id,
                rank: record.rank,
            }
        })
        .collect();

    let total = items.len();
    let elapsed_ms = start.elapsed().as_millis() as u64;

    tracing::debug!(
        "FTS5 search for '{}' returned {} results in {}ms",
        request.query,
        total,
        elapsed_ms
    );

    EntitySearchApiResponse::Success(EntitySearchResponse {
        success: true,
        returned: items.len(),
        items,
        elapsed_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_entity_search_request_defaults() {
        let request = EntitySearchRequest {
            query: "test".to_string(),
            project_id: Some(1),
            project_path: None,
            limit: 0, // Will use default
            kind_filter: None,
        };

        assert_eq!(request.limit, 0); // Default will be applied by serde
    }
}
