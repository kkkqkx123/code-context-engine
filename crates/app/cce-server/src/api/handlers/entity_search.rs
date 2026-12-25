//! Entity search handler (portable substring syntax)
//!
//! Provides full-text search for entity names and signatures through the
//! shared metadata contract; kind filters and file exclusions are pushed into
//! the storage query before the requested limit is applied.

use axum::extract::State;

use cce_api::models::{
    EntitySearchRequest, EntitySearchResponse, EntitySearchResult, ErrorResponse, PageMeta,
};
use cce_types::error_codes;
use cce_utils::text::is_blank;

use crate::api::extract::Json;
use crate::api::response::ApiResult;
use cce_storage_common::MetadataStorage;

/// Unified response type for entity search handler
pub type EntitySearchApiResponse = ApiResult<EntitySearchResponse>;

/// Trim and validate the requested entity kinds. Blank entries are
/// rejected so a typo never silently widens or narrows the query.
fn validate_kinds(raw: &[String]) -> Result<Vec<String>, ErrorResponse> {
    let mut kinds = Vec::with_capacity(raw.len());
    for entry in raw {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            return Err(ErrorResponse::new(
                error_codes::INVALID_INPUT,
                "kinds contains a blank entry",
            )
            .with_field("kinds"));
        }
        kinds.push(trimmed.to_string());
    }
    Ok(kinds)
}

/// Handle entity search request through the metadata full-text contract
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

    if is_blank(&request.query) {
        return EntitySearchApiResponse::Error(
            ErrorResponse::new(error_codes::INVALID_REQUEST, "Search query cannot be empty")
                .with_field("query"),
        );
    }
    if request.limit == 0 || request.limit > 100 {
        return EntitySearchApiResponse::Error(
            ErrorResponse::new(
                error_codes::INVALID_INPUT,
                "limit must be between 1 and 100",
            )
            .with_field("limit"),
        );
    }
    if request.project_id <= 0 {
        return EntitySearchApiResponse::Error(
            ErrorResponse::new(error_codes::INVALID_INPUT, "project_id must be positive")
                .with_field("project_id"),
        );
    }
    let kinds = match validate_kinds(&request.kinds) {
        Ok(kinds) => kinds,
        Err(error) => return EntitySearchApiResponse::Error(error),
    };
    let project_id = request.project_id;

    let service = cce_server_shared::services::search::SearchService::new(&state);
    let records = match service
        .run_entity_search(project_id, &request.query, request.limit, &kinds)
        .await
    {
        Ok(records) => records,
        Err(error) => {
            tracing::error!("entity full-text search failed: {}", error);
            return EntitySearchApiResponse::Error(ErrorResponse::new(
                error.error_code(),
                format!("Entity search failed: {error}"),
            ));
        }
    };

    let file_ids: Vec<i64> = records.iter().map(|record| record.file_id).collect();
    let file_paths: std::collections::HashMap<i64, String> = match state.engine.metadata_store() {
        Some(store) => match store.files_by_ids(project_id, &file_ids).await {
            Ok(files) => files.into_iter().map(|file| (file.id, file.path)).collect(),
            Err(error) => {
                tracing::error!("entity search file path lookup failed: {error}");
                return EntitySearchApiResponse::Error(ErrorResponse::new(
                    error_codes::STORAGE_ERROR,
                    "Failed to resolve file paths for entity search results",
                ));
            }
        },
        None => {
            return EntitySearchApiResponse::Error(ErrorResponse::new(
                error_codes::SERVICE_UNAVAILABLE,
                "Metadata store is not configured",
            ));
        }
    };
    let entity_ids: Vec<i64> = records.iter().map(|record| record.id).collect();
    let stable_ids = relation::stable_symbol_ids(&state, project_id, &entity_ids).await;

    let items: Vec<EntitySearchResult> = records
        .into_iter()
        .map(|record| {
            let file_path = file_paths.get(&record.file_id).cloned();
            let stable_symbol_id = stable_ids.get(&record.id).cloned();
            EntitySearchResult {
                stable_id: stable_symbol_id,
                name: record.name,
                kind: record.kind,
                file_id: record.file_id,
                file_path,
                signature: record.signature,
                start_line: record.span_start_row.map(|row| (row + 1) as u32),
                end_line: record.span_end_row.map(|row| (row + 1) as u32),
                depth: record.depth,
                parent_id: record.parent_id,
                project_id: record.project_id,
                rank: record.rank,
            }
        })
        .collect();

    let elapsed_ms = start.elapsed().as_millis() as u64;
    let returned = items.len();
    EntitySearchApiResponse::Success(EntitySearchResponse {
        page: PageMeta::unknown(returned, request.limit),
        items,
        elapsed_ms,
    })
}

use cce_server_shared::services::relation;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_reject_blank_entries() {
        assert!(validate_kinds(&[" ".to_string()]).is_err());
        assert_eq!(
            validate_kinds(&["function".to_string(), " method ".to_string()]).expect("valid kinds"),
            vec!["function".to_string(), "method".to_string()]
        );
        assert!(validate_kinds(&[]).expect("no filter").is_empty());
    }

    #[test]
    fn test_entity_search_request_defaults() {
        let request = EntitySearchRequest {
            query: "test".to_string(),
            project_id: 1,
            limit: 20,
            kinds: Vec::new(),
        };
        assert_eq!(request.limit, 20);
    }
}
