//! Function calls handlers
//!
//! Provides function callees and callers query functionality. Both handlers
//! decode the wire parameters, delegate to the shared relation service, and map
//! the neutral edge list onto the response shape.

use axum::extract::State;

use cce_api::models::{
    CallChainNode, EntityRelationQuery, ErrorResponse, FunctionCallersResponse,
    FunctionCallsResponse, PageMeta,
};
use cce_server_shared::services::relation::{self, CallEdges, RelationFilterSpec, edge_node};
use cce_types::error_codes;

use crate::api::extract::{Path, Query as QueryParams};
use crate::api::response::{ApiResult, relation_error};

/// Translate the wire filter parameters into the shared filter spec.
///
/// Pagination stays with the caller: the spec only carries filter values
/// and the service builds the final query options in one step.
pub(super) fn params_to_spec(filter: &EntityRelationQuery) -> RelationFilterSpec {
    RelationFilterSpec {
        exclude_tests: filter.exclude_tests,
        directory_prefix: filter.directory_prefix.clone(),
        excluded_files: filter.excluded_files.clone(),
        domains: filter.domains.clone(),
        include_external: filter.include_external,
    }
}

fn direct_options(params: &EntityRelationQuery) -> cce_orchestrator::query::RelationQueryOptions {
    params_to_spec(params)
        .with_default_call_domain()
        .into_options(1, params.offset, params.limit)
}

/// Invalid project id shared by the entity handlers.
fn invalid_project() -> ErrorResponse {
    ErrorResponse::new(error_codes::INVALID_REQUEST, "Invalid project_id").with_field("project_id")
}

/// Handle function calls request (get callees)
#[utoipa::path(
    get, path = "/api/project/{project_id}/function/{id}/calls", tag = "Entity",
    params(EntityRelationQuery, ("project_id" = i64, Path, description = "Project id"), ("id" = String, Path, description = "Function id or symbol seed")),
    responses(
        (status = 200, body = FunctionCallsResponse, description = "Success"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Resource not found"),
        (status = 409, body = ErrorResponse, description = "Ambiguous symbol seed"),
        (status = 503, body = ErrorResponse, description = "Index unavailable"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_function_calls(
    State(state): State<cce_server_shared::context::SharedContext>,
    Path((project_id, id)): Path<(i64, String)>,
    QueryParams(params): QueryParams<EntityRelationQuery>,
) -> ApiResult<FunctionCallsResponse> {
    if project_id <= 0 {
        return ApiResult::Error(invalid_project());
    }
    let options = direct_options(&params);
    let CallEdges {
        subject,
        total,
        items,
        stamp,
    } = match relation::callees(&state, project_id, &id, &options).await {
        Ok(edges) => edges,
        Err(error) => return ApiResult::Error(relation_error(error)),
    };
    let callees: Vec<CallChainNode> = items.iter().map(|edge| edge_node(edge, false)).collect();
    let returned = callees.len();
    ApiResult::Success(FunctionCallsResponse {
        relation: stamp.meta(),
        function_id: subject.stable_id,
        function_name: subject.name,
        callees,
        page: PageMeta::from_total(total, returned),
    })
}

/// Handle function callers request
#[utoipa::path(
    get, path = "/api/project/{project_id}/function/{id}/callers", tag = "Entity",
    params(EntityRelationQuery, ("project_id" = i64, Path, description = "Project id"), ("id" = String, Path, description = "Function id or symbol seed")),
    responses(
        (status = 200, body = FunctionCallersResponse, description = "Success"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Resource not found"),
        (status = 409, body = ErrorResponse, description = "Ambiguous symbol seed"),
        (status = 503, body = ErrorResponse, description = "Index unavailable"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_function_callers(
    State(state): State<cce_server_shared::context::SharedContext>,
    Path((project_id, id)): Path<(i64, String)>,
    QueryParams(params): QueryParams<EntityRelationQuery>,
) -> ApiResult<FunctionCallersResponse> {
    if project_id <= 0 {
        return ApiResult::Error(invalid_project());
    }
    let options = direct_options(&params);
    let CallEdges {
        subject,
        total,
        items,
        stamp,
    } = match relation::callers(&state, project_id, &id, &options).await {
        Ok(edges) => edges,
        Err(error) => return ApiResult::Error(relation_error(error)),
    };
    let callers: Vec<CallChainNode> = items.iter().map(|edge| edge_node(edge, true)).collect();
    let returned = callers.len();
    ApiResult::Success(FunctionCallersResponse {
        relation: stamp.meta(),
        function_id: subject.stable_id,
        function_name: subject.name,
        callers,
        page: PageMeta::from_total(total, returned),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> EntityRelationQuery {
        EntityRelationQuery {
            direction: cce_api::models::CallChainDirection::Out,
            max_depth: 3,
            offset: 10,
            limit: 50,
            exclude_tests: true,
            directory_prefix: Some("src/flask".to_string()),
            excluded_files: vec!["src/flask/app.py".to_string()],
            domains: vec!["call".to_string()],
            include_external: false,
        }
    }

    #[test]
    fn test_params_to_options() {
        let opts = direct_options(&params());
        assert_eq!(opts.offset, 10);
        assert_eq!(opts.limit, 50);
        assert!(!opts.exclude_content_types.is_empty());
        assert_eq!(opts.directory_prefix.as_deref(), Some("src/flask"));
        assert_eq!(opts.excluded_files.len(), 1);
        assert_eq!(opts.relation_domains, vec!["call".to_string()]);
        assert!(!opts.include_external);
    }
}
