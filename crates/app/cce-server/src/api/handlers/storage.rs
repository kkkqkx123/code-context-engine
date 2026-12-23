//! Storage management handlers
//!
//! This module provides handlers for storage management including:
//! - Clear index
//! - Delete file/entity
//! - Index statistics
//! - Storage status

use crate::api::extract::{Json, Path, Query};
use crate::api::response::ApiResult;
use crate::api::validation::validate_project_id;
use axum::extract::State;
use cce_api::models::{
    BackendResultInfo, BatchDeleteRequest, BatchDeleteResponse, ClearIndexRequest,
    ClearIndexResponse, DeleteEntityResponse, DeleteFileResponse, ErrorResponse, IndexStatistics,
    IndexStatsResponse, QdrantProcessInfo, QdrantProcessStatus, StorageComponentStatus,
    StorageQuery, StorageStatus, StorageStatusResponse,
};
use cce_orchestrator::index::{MetadataDiagnostics, MetadataStore};
use cce_server_shared::maintenance::ProjectIndexMaintenanceService;
use cce_storage_common::MetadataStorage;
use cce_storage_common::metadb::MetadataBackendStore;
use cce_storage_common::{FulltextStorage, VectorStorage};
use cce_types::error_codes;

/// Backend-neutral metadata diagnostics snapshot.
async fn metadata_diagnostics(store: &MetadataStore) -> MetadataDiagnostics {
    match store {
        MetadataBackendStore::Local(client) => client.diagnose_summary().await,
        MetadataBackendStore::Remote(client) => {
            let health = client.health().await;
            let size = client.db_size().await;
            MetadataDiagnostics {
                reachable: *health.as_ref().unwrap_or(&false),
                version: None,
                size_bytes: *size.as_ref().unwrap_or(&0),
                error: health
                    .as_ref()
                    .err()
                    .map(|error| error.to_string())
                    .or_else(|| size.as_ref().err().map(|error| error.to_string())),
            }
        }
    }
}

// ============================================================================
// Clear Index
// ============================================================================

/// Handle clear index request
///
/// Uses ProjectIndexMaintenanceService to coordinate Qdrant, BM25, SQLite,
/// relations, and cache cleanup. Returns per-backend results so partial
/// failures are observable. Always idempotent.
#[utoipa::path(
    delete, path = "/api/index", tag = "Storage",
    request_body = ClearIndexRequest,
    responses(
        (status = 200, body = ClearIndexResponse, description = "Success"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Resource not found"),
        (status = 503, body = ErrorResponse, description = "One or more backends failed to clear"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_clear_index(
    State(state): State<cce_server_shared::context::SharedContext>,
    Json(request): Json<ClearIndexRequest>,
) -> ApiResult<ClearIndexResponse> {
    let start = std::time::Instant::now();

    if request.project_id <= 0 {
        return ApiResult::Error(ErrorResponse::new(
            error_codes::INVALID_REQUEST,
            "project_id must be a positive integer",
        ));
    }

    let maintenance = ProjectIndexMaintenanceService::new(
        state.engine.clone(),
        Some(state.engine.vector_clone()),
        Some(state.engine.fulltext_clone()),
        state.engine.metadata_store(),
    );

    let m_result = maintenance.clear_project_index(request.project_id).await;

    if !m_result.success {
        let backends: Vec<BackendResultInfo> = m_result
            .backends
            .into_iter()
            .map(|b| BackendResultInfo {
                backend: b.backend.to_string(),
                ok: b.ok,
                detail: b.detail,
            })
            .collect();
        let failed_backends: Vec<&str> = backends
            .iter()
            .filter(|b| !b.ok)
            .map(|b| b.backend.as_str())
            .collect();
        let details = serde_json::json!({
            "project_id": request.project_id,
            "backends": backends,
        });
        let mut error = ErrorResponse::with_details(
            error_codes::SERVICE_UNAVAILABLE,
            format!(
                "Index clearance failed for backend(s): {}",
                failed_backends.join(", ")
            ),
            details,
        )
        .with_field("backends");
        error.error.hint = Some(
            "Inspect error.details.backends for per-backend failure reasons before retrying"
                .to_string(),
        );
        return ApiResult::Error(error);
    }

    let response = ClearIndexResponse {
        success: true,
        project_id: request.project_id,
        backends: m_result
            .backends
            .into_iter()
            .map(|b| BackendResultInfo {
                backend: b.backend.to_string(),
                ok: b.ok,
                detail: b.detail,
            })
            .collect(),
        elapsed_ms: start.elapsed().as_millis() as u64,
        message: "Index clearance completed.".to_string(),
    };

    ApiResult::Success(response)
}

// ============================================================================
// Delete Operations
// ============================================================================

/// Handle delete file request
///
/// Removes all data associated with a file across all storage backends,
/// scoped to the specified project.
#[utoipa::path(
    delete, path = "/api/index/file/{path}", tag = "Storage",
    params(StorageQuery, ("path" = String, Path, description = "File path")),
    responses(
        (status = 200, body = DeleteFileResponse, description = "Success"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Resource not found"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_delete_file(
    State(state): State<cce_server_shared::context::SharedContext>,
    Path(file_path): Path<String>,
    Query(query): Query<StorageQuery>,
) -> ApiResult<DeleteFileResponse> {
    let start = std::time::Instant::now();
    let project_id = query.project_id;

    if let Err(e) = validate_project_id(project_id) {
        tracing::warn!(%project_id, "Invalid project_id in delete file request");
        return ApiResult::Error(ErrorResponse::new(
            error_codes::INVALID_REQUEST,
            format!("Invalid project_id: {}", e),
        ));
    }

    let group_id = resolve_group_id(&state, project_id).await;

    // Step 1: Remove from vector store
    let mut vectors_deleted = 0usize;
    {
        let vector = state.engine.vector();
        if let Some(ref gid) = group_id {
            let result = vector
                .delete_by_file_path_scoped(&file_path, gid, None)
                .await;
            match result {
                Ok(deleted) => {
                    vectors_deleted = deleted;
                    tracing::info!(file = %file_path, %project_id, deleted, "Deleted vectors from vector store");
                }
                Err(e) => {
                    tracing::error!(file = %file_path, error = %e, "Failed to delete vectors from vector store");
                    return ApiResult::Error(ErrorResponse::with_details(
                        error_codes::STORAGE_ERROR,
                        format!("Failed to delete vectors: {}", e),
                        file_path,
                    ));
                }
            }
        }
    }

    // Step 2: Remove from BM25
    let bm25_deleted = {
        let client = state.engine.fulltext_clone();
        let result = client
            .delete_by_file_path_scoped(&client.configured_index_name(), &file_path, project_id)
            .await;
        match result {
            Ok(deleted) => {
                tracing::info!(file = %file_path, %project_id, deleted, "Deleted documents from BM25");
                deleted
            }
            Err(e) => {
                tracing::error!(file = %file_path, error = %e, "Failed to delete from BM25");
                return ApiResult::Error(ErrorResponse::with_details(
                    error_codes::STORAGE_ERROR,
                    format!("Failed to delete from BM25: {}", e),
                    file_path,
                ));
            }
        }
    };

    // Step 3: Remove relations via the hot-update incremental path.
    // The full-index builder is round-local and retired at publish, so no
    // direct builder mutation occurs here. Deletions publish a delta over the
    // base cache; the shared snapshot stays immutable.
    let relations_deleted;
    {
        let estimate = estimate_file_relation_count(&state, project_id, &file_path).await;
        if let Ok(coordinator) = state.engine.get_hot_update_coordinator(project_id).await {
            let coordinator = coordinator.lock().await;
            if let Err(error) = coordinator
                .run_explicit_changes(vec![(std::path::PathBuf::from(&file_path), true)])
                .await
            {
                tracing::warn!(
                    project_id,
                    file = %file_path,
                    error = %error,
                    "Failed to publish relation delta after file deletion"
                );
                relations_deleted = 0;
            } else {
                relations_deleted = estimate;
                tracing::info!(file = %file_path, relations = relations_deleted, "Deleted relations via delta");
            }
        } else {
            relations_deleted = 0;
        }
    }

    // Step 4: Remove entity detail mappings and file summary mappings
    if let Some(store) = state.engine.metadata_store()
        && let Ok(project) = store.for_project(project_id)
    {
        let file_id_opt = match project.file_by_path(project_id, &file_path).await {
            Ok(record) => record.map(|record| record.id),
            Err(e) => {
                tracing::error!(file = %file_path, error = %e, "Failed to query file_id");
                return ApiResult::Error(ErrorResponse::with_details(
                    error_codes::STORAGE_ERROR,
                    format!("Failed to query file: {}", e),
                    file_path,
                ));
            }
        };

        if let Some(file_id_num) = file_id_opt
            && let Err(e) = project
                .mappings_delete_by_file_id(project_id, file_id_num)
                .await
        {
            tracing::error!(file = %file_path, error = %e, "Failed to delete entity mappings");
        }
    }

    let response = DeleteFileResponse {
        success: true,
        message: format!("File deleted successfully: {}", file_path),
        file_path,
        vectors_deleted,
        bm25_documents_deleted: bm25_deleted,
        relations_deleted,
        elapsed_ms: start.elapsed().as_millis() as u64,
    };

    ApiResult::Success(response)
}

/// Handle delete entity request
///
/// Removes a specific entity and all its associated data
/// across all storage backends, scoped to the specified project.
#[utoipa::path(
    delete, path = "/api/index/entity/{id}", tag = "Storage",
    params(StorageQuery, ("id" = u64, Path, description = "Entity id")),
    responses(
        (status = 200, body = DeleteEntityResponse, description = "Success"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Resource not found"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_delete_entity(
    State(state): State<cce_server_shared::context::SharedContext>,
    Path(entity_id): Path<u64>,
    Query(query): Query<StorageQuery>,
) -> ApiResult<DeleteEntityResponse> {
    let start = std::time::Instant::now();
    let project_id = query.project_id;

    if let Err(e) = validate_project_id(project_id) {
        tracing::warn!(%project_id, "Invalid project_id in delete entity request");
        return ApiResult::Error(ErrorResponse::new(
            error_codes::INVALID_REQUEST,
            format!("Invalid project_id: {}", e),
        ));
    }

    let group_id = resolve_group_id(&state, project_id).await;

    // Step 1: Get entity file path from the published snapshot (read-only).
    let entity_file_path = cce_server_shared::services::relation::entity_file_path(
        &state,
        project_id,
        cce_types::EntityId(entity_id),
    )
    .await;

    // Step 2: Remove from vector store
    let mut vectors_deleted = 0usize;
    {
        let vector = state.engine.vector();
        if let Some(ref file_path) = entity_file_path
            && let Some(ref gid) = group_id
        {
            let result = vector
                .delete_by_file_path_scoped(file_path, gid, None)
                .await;
            if let Ok(deleted) = result {
                vectors_deleted = deleted;
            }
        }
    }

    // Step 3: Remove from BM25
    let mut bm25_deleted = 0usize;
    {
        if let Some(ref file_path) = entity_file_path {
            let client = state.engine.fulltext_clone();
            let result = client
                .delete_by_file_path_scoped(&client.configured_index_name(), file_path, project_id)
                .await;
            if let Ok(deleted) = result {
                bm25_deleted = deleted;
            }
        }
    }

    // Step 4: Remove relations via the hot-update incremental path.
    let mut relations_deleted = 0;
    {
        if let Some(ref file_path) = entity_file_path {
            if let Ok(coordinator) = state.engine.get_hot_update_coordinator(project_id).await {
                let coordinator = coordinator.lock().await;
                match coordinator
                    .run_explicit_changes(vec![(std::path::PathBuf::from(file_path), true)])
                    .await
                {
                    Ok(_) => relations_deleted = 1,
                    Err(error) => tracing::warn!(
                        project_id,
                        error = %error,
                        "Failed to publish relation delta after entity deletion"
                    ),
                }
            }
        } else {
            tracing::warn!(
                entity_id = entity_id,
                "Cannot delete entity without file path"
            );
        }
    }

    // Step 5: Remove entity detail mapping through the relation contract
    if let Some(store) = state.engine.metadata_store()
        && let Ok(project) = store.for_project(project_id)
    {
        let _ = project
            .mappings_delete_by_entity_id(project_id, entity_id as i64)
            .await;
    }

    let response = DeleteEntityResponse {
        success: true,
        message: format!("Entity deleted successfully: {}", entity_id),
        entity_id,
        vectors_deleted,
        bm25_documents_deleted: bm25_deleted,
        relations_deleted,
        elapsed_ms: start.elapsed().as_millis() as u64,
    };

    ApiResult::Success(response)
}

/// Handle batch delete request
///
/// Batch deletes files and entities from all storage backends,
/// scoped to the specified project.
#[utoipa::path(
    delete, path = "/api/index/batch", tag = "Storage",
    params(StorageQuery),
    request_body = BatchDeleteRequest,
    responses(
        (status = 200, body = BatchDeleteResponse, description = "Success"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Resource not found"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_batch_delete(
    State(state): State<cce_server_shared::context::SharedContext>,
    Query(query): Query<StorageQuery>,
    Json(request): Json<BatchDeleteRequest>,
) -> ApiResult<BatchDeleteResponse> {
    let start = std::time::Instant::now();
    let project_id = query.project_id;

    if let Err(e) = validate_project_id(project_id) {
        tracing::warn!(%project_id, "Invalid project_id in batch delete request");
        return ApiResult::Error(ErrorResponse::new(
            error_codes::INVALID_REQUEST,
            format!("Invalid project_id: {}", e),
        ));
    }

    let mut errors: Vec<String> = Vec::new();
    let mut files_deleted = 0;
    let mut entities_deleted = 0;

    let group_id = resolve_group_id(&state, project_id).await;

    // Batch vector delete: one native batch for all files instead of one
    // HTTP round-trip per file.
    if !request.file_paths.is_empty()
        && let Some(ref gid) = group_id
    {
        let vector = state.engine.vector();
        let paths: Vec<&str> = request.file_paths.iter().map(String::as_str).collect();
        if let Err(e) = vector.delete_by_file_paths_scoped(&paths, gid, None).await {
            for file_path in &request.file_paths {
                errors.push(format!(
                    "Failed to delete file {} from vector store: {}",
                    file_path, e
                ));
            }
        }
    }

    // Delete files
    for file_path in &request.file_paths {
        // Delete from BM25
        {
            let client = state.engine.fulltext_clone();
            let result = client
                .delete_by_file_path_scoped(&client.configured_index_name(), file_path, project_id)
                .await;
            if let Err(e) = result {
                errors.push(format!(
                    "Failed to delete file {} from BM25: {}",
                    file_path, e
                ));
                continue;
            }
        }

        files_deleted += 1;
    }

    // Delete entities
    let mut delta_files: Vec<std::path::PathBuf> = request
        .file_paths
        .iter()
        .map(std::path::PathBuf::from)
        .collect();
    for entity_id in &request.entity_ids {
        let eid = cce_types::EntityId(*entity_id);

        let file_path =
            cce_server_shared::services::relation::entity_file_path(&state, project_id, eid).await;

        if let Some(ref fp) = file_path {
            {
                let vector = state.engine.vector();
                if let Some(ref gid) = group_id {
                    let result = vector.delete_by_file_path_scoped(fp, gid, None).await;
                    if let Err(e) = result {
                        errors.push(format!(
                            "Failed to delete entity {} from vector store: {}",
                            entity_id, e
                        ));
                        continue;
                    }
                }
            }

            {
                let client = state.engine.fulltext_clone();
                let result = client
                    .delete_by_file_path_scoped(&client.configured_index_name(), fp, project_id)
                    .await;
                if let Err(e) = result {
                    errors.push(format!(
                        "Failed to delete entity {} from BM25: {}",
                        entity_id, e
                    ));
                    continue;
                }
            }
        }

        if let Some(ref fp) = file_path {
            delta_files.push(std::path::PathBuf::from(fp));
        } else {
            tracing::warn!(
                entity_id = entity_id,
                "Cannot delete entity without file path in batch"
            );
        }

        entities_deleted += 1;
    }

    // Publish relation deletions as one incremental delta. No builder is
    // touched; the delta flows through the base cache and runtime.
    if !delta_files.is_empty() {
        let changes: Vec<(std::path::PathBuf, bool)> =
            delta_files.into_iter().map(|path| (path, true)).collect();
        if let Ok(coordinator) = state.engine.get_hot_update_coordinator(project_id).await {
            let coordinator = coordinator.lock().await;
            if let Err(error) = coordinator.run_explicit_changes(changes).await {
                errors.push(format!("Failed to publish relation delta: {error}"));
            }
        } else {
            errors.push("Hot-update coordinator unavailable for relation delta".to_string());
        }
    }

    let response = BatchDeleteResponse {
        success: errors.is_empty(),
        files_deleted,
        entities_deleted,
        errors,
        elapsed_ms: start.elapsed().as_millis() as u64,
    };

    ApiResult::Success(response)
}

// ============================================================================
// Statistics & Status
// ============================================================================

/// Handle index stats request
#[utoipa::path(
    get, path = "/api/index/stats", tag = "Storage",
    params(StorageQuery),
    responses(
        (status = 200, body = IndexStatsResponse, description = "Success"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Resource not found"),
        (status = 503, body = ErrorResponse, description = "Relation snapshot unavailable"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_index_stats(
    State(state): State<cce_server_shared::context::SharedContext>,
    Query(query): Query<StorageQuery>,
) -> ApiResult<IndexStatsResponse> {
    let start = std::time::Instant::now();
    let project_id = query.project_id;

    // Get statistics from the published relation snapshot (read-only).
    let Some((total_entities, total_relations)) =
        cce_server_shared::services::relation::published_relation_counts(&state, project_id).await
    else {
        return ApiResult::Error(
            ErrorResponse::new(
                error_codes::SERVICE_UNAVAILABLE,
                "Relation snapshot is unavailable; cannot report entity and relation counts",
            )
            .with_hint("Ensure the project index is initialized and relation runtime is enabled"),
        );
    };

    // Resolve vector group ID
    let group_id = resolve_group_id(&state, project_id).await;

    // Get vector stats (project-scoped via group filter)
    let vector_count = if let Some(gid) = &group_id {
        state
            .engine
            .vector()
            .count_points_by_group(gid)
            .await
            .unwrap_or(0)
    } else {
        0
    };

    // Get BM25 stats (project-scoped)
    let bm25_doc_count = {
        let client = state.engine.fulltext_clone();
        client
            .document_count_by_project(project_id)
            .await
            .unwrap_or(0)
    };

    // Get file count through the relation contract (project-scoped)
    let file_count = if let Some(store) = state.engine.metadata_store()
        && let Ok(project) = store.for_project(project_id)
    {
        // `files_count` is epoch-scoped; the stats endpoint reports the
        // project row total, resolved through the visible file listing.
        match project.files_visible_hashes(project_id).await {
            Ok(hashes) => hashes.len(),
            Err(_) => 0,
        }
    } else {
        0
    };

    let response = IndexStatsResponse {
        success: true,
        statistics: IndexStatistics {
            total_entities,
            total_relations,
            total_vectors: vector_count,
            total_bm25_documents: bm25_doc_count,
            total_files: file_count,
        },
        elapsed_ms: start.elapsed().as_millis() as u64,
    };

    ApiResult::Success(response)
}

/// Handle storage status request
///
/// Checks all storage components and returns their status.
/// Uses vector diagnostics for comprehensive health assessment.
#[utoipa::path(
    get, path = "/api/storage/status", tag = "Storage",
    responses(
        (status = 200, body = StorageStatusResponse, description = "Success"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Resource not found"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_storage_status(
    State(state): State<cce_server_shared::context::SharedContext>,
) -> ApiResult<StorageStatusResponse> {
    // Check vector store with comprehensive diagnostics
    let vector_storage = {
        let vector = state.engine.vector();
        let diag = vector.diagnose_summary().await;
        StorageComponentStatus {
            backend: vector.backend_name().to_string(),
            connected: diag.reachable,
            item_count: diag.points_count as usize,
            disk_usage_mb: 0.0, // Neither backend exposes disk usage here
            version: diag.version,
            last_error: diag.error,
        }
    };

    // Check BM25 through the backend-neutral diagnostics snapshot.
    let bm25_storage = {
        let fulltext = state.engine.fulltext();
        let diag = fulltext.diagnose_summary().await;
        StorageComponentStatus {
            backend: fulltext.backend_name().to_string(),
            connected: diag.reachable,
            item_count: diag.documents_count as usize,
            disk_usage_mb: 0.0,
            version: diag.version,
            last_error: diag.error,
        }
    };

    // Check relation through the backend-neutral diagnostics snapshot.
    let relation_storage = match state.engine.metadata_store() {
        Some(store) => {
            let diag = metadata_diagnostics(&store).await;
            StorageComponentStatus {
                backend: store.backend_name().to_string(),
                connected: diag.reachable,
                item_count: 0,
                disk_usage_mb: diag.size_bytes as f64 / 1024.0 / 1024.0,
                version: diag.version,
                last_error: diag.error,
            }
        }
        None => StorageComponentStatus {
            backend: "unconfigured".to_string(),
            connected: false,
            item_count: 0,
            disk_usage_mb: 0.0,
            version: None,
            last_error: Some("Relation backend is not configured".to_string()),
        },
    };

    // Get vector process info if subprocess management is available.
    // The snapshot already carries wire types so this module never names
    // the backend domain status.
    let process_status = if let Some((managed, status)) = state.qdrant_status_snapshot().await {
        Some(QdrantProcessInfo {
            managed,
            running: matches!(status, QdrantProcessStatus::Running),
            status,
        })
    } else {
        let managed = state.engine.vector().managed_process().unwrap_or(false);
        Some(QdrantProcessInfo {
            managed,
            status: if vector_storage.connected {
                QdrantProcessStatus::Running
            } else {
                QdrantProcessStatus::Stopped
            },
            running: vector_storage.connected,
        })
    };

    // Calculate total disk usage (approximate)
    let total_disk_usage_mb =
        vector_storage.disk_usage_mb + bm25_storage.disk_usage_mb + relation_storage.disk_usage_mb;

    let status = StorageStatus {
        vector_storage,
        bm25_storage,
        relation_storage,
        total_disk_usage_mb,
        process_status,
    };

    let response = StorageStatusResponse {
        success: true,
        status,
    };

    ApiResult::Success(response)
}

/// Resolve the vector group_id from a project_id using the project registry.
///
/// Returns `None` if the project is not found or has no root_path configured.
pub(crate) async fn resolve_group_id(
    state: &cce_server_shared::context::SharedContext,
    project_id: i64,
) -> Option<String> {
    let registry = state.engine.project_registry();
    match registry.get_or_load(project_id).await {
        Ok(entry) => {
            let gid = cce_storage_common::generate_project_group_id(
                project_id,
                &entry.metadata.root_path,
            );
            Some(gid)
        }
        Err(e) => {
            tracing::warn!(
                project_id,
                error = %e,
                "Failed to resolve project for scoped deletion, falling back to unscoped"
            );
            None
        }
    }
}

/// Estimate a file's relation count from the published snapshot for delete responses.
async fn estimate_file_relation_count(
    state: &cce_server_shared::context::SharedContext,
    project_id: i64,
    file_path: &str,
) -> usize {
    cce_server_shared::services::relation::file_relation_count(state, project_id, file_path)
        .await
        .unwrap_or(0)
}
