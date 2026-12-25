//! Relation handlers
//!
//! Provides call chain queries, call path finding, and inheritance relations.
//! Every handler decodes its wire parameters and maps the shared relation
//! service result onto the response shape.

use cce_api::models::{
    CallChainDirection, CallChainNode, CallChainResponse, CallPathQuery, CallPathResponse,
    ClassImplementationsResponse, ClassInheritanceResponse, ClassRelation, EntityRelationQuery,
    ErrorResponse, InterfaceRelation, PageMeta,
};
use cce_server_shared::services::relation::{self, CallDirection};

use crate::api::response::{ApiResult, relation_error};

use super::calls::params_to_spec;
use crate::api::extract::{Path, Query as QueryParams};
use axum::extract::State;

/// Handle call chain request
#[utoipa::path(
    get, path = "/api/project/{project_id}/call-chain/{id}", tag = "Entity",
    params(EntityRelationQuery, ("project_id" = i64, Path, description = "Project id"), ("id" = String, Path, description = "Entity id")),
    responses(
        (status = 200, body = CallChainResponse, description = "Success"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Resource not found"),
        (status = 409, body = ErrorResponse, description = "Ambiguous symbol seed"),
        (status = 503, body = ErrorResponse, description = "Index unavailable"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_call_chain(
    State(state): State<cce_server_shared::context::SharedContext>,
    Path((project_id, id)): Path<(i64, String)>,
    QueryParams(params): QueryParams<EntityRelationQuery>,
) -> ApiResult<CallChainResponse> {
    let direction = match params.direction {
        CallChainDirection::Out => CallDirection::Forward,
        CallChainDirection::In => CallDirection::Backward,
    };
    let options = params_to_spec(&params)
        .with_default_call_domain()
        .into_options(params.max_depth, params.offset, params.limit);
    match relation::call_chain(&state, project_id, &id, direction, options).await {
        Ok(page) => {
            let call_chain: Vec<CallChainNode> = page
                .items
                .into_iter()
                .map(relation::chain_node_wire)
                .collect();
            let returned = call_chain.len();
            ApiResult::Success(CallChainResponse {
                relation: page.stamp.meta(),
                function_id: page.function.stable_id,
                function_name: page.function.name,
                direction: direction.wire(),
                max_depth: page.max_depth,
                page: PageMeta::from_total(page.total, returned),
                call_chain,
            })
        }
        Err(error) => ApiResult::Error(relation_error(error)),
    }
}

/// Handle call path request
#[utoipa::path(
    get, path = "/api/project/{project_id}/call-path", tag = "Entity",
    params(CallPathQuery, ("project_id" = i64, Path, description = "Project id")),
    responses(
        (status = 200, body = CallPathResponse, description = "Success"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Resource not found"),
        (status = 409, body = ErrorResponse, description = "Ambiguous symbol seed"),
        (status = 503, body = ErrorResponse, description = "Index unavailable"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_call_path(
    State(state): State<cce_server_shared::context::SharedContext>,
    Path(project_id): Path<i64>,
    QueryParams(params): QueryParams<CallPathQuery>,
) -> ApiResult<CallPathResponse> {
    match relation::call_path(
        &state,
        project_id,
        &params.start_id,
        &params.end_id,
        params.max_depth,
    )
    .await
    {
        Ok(result) => {
            let path = result
                .path
                .map(|nodes| nodes.into_iter().map(relation::chain_node_wire).collect());
            let path_found = path.is_some();
            let path_length = path.as_ref().map(Vec::len).unwrap_or_default();
            ApiResult::Success(CallPathResponse {
                relation: result.stamp.meta(),
                start_function_id: result.start.stable_id,
                end_function_id: result.end.stable_id,
                path_found,
                path: path.unwrap_or_default(),
                path_length,
            })
        }
        Err(error) => ApiResult::Error(relation_error(error)),
    }
}

/// Handle class inheritance request
#[utoipa::path(
    get, path = "/api/project/{project_id}/class/{id}/inheritance", tag = "Entity",
    params(("project_id" = i64, Path, description = "Project id"), ("id" = String, Path, description = "Class id")),
    responses(
        (status = 200, body = ClassInheritanceResponse, description = "Success"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Resource not found"),
        (status = 409, body = ErrorResponse, description = "Ambiguous symbol seed"),
        (status = 503, body = ErrorResponse, description = "Index unavailable"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_class_inheritance(
    State(state): State<cce_server_shared::context::SharedContext>,
    Path((project_id, id)): Path<(i64, String)>,
) -> ApiResult<ClassInheritanceResponse> {
    match relation::class_hierarchy(&state, project_id, &id).await {
        Ok(hierarchy) => ApiResult::Success(ClassInheritanceResponse {
            relation: hierarchy.stamp.meta(),
            class_id: hierarchy.class.stable_id,
            class_name: hierarchy.class.name,
            base_classes: hierarchy
                .ancestors
                .into_iter()
                .map(|(entity, depth)| ClassRelation {
                    class_id: entity.stable_id,
                    class_name: entity.name,
                    file_path: entity.file_path,
                    depth,
                })
                .collect(),
            derived_classes: hierarchy
                .descendants
                .into_iter()
                .map(|(entity, depth)| ClassRelation {
                    class_id: entity.stable_id,
                    class_name: entity.name,
                    file_path: entity.file_path,
                    depth,
                })
                .collect(),
        }),
        Err(error) => ApiResult::Error(relation_error(error)),
    }
}

/// Handle class implementations request
#[utoipa::path(
    get, path = "/api/project/{project_id}/class/{id}/implementations", tag = "Entity",
    params(("project_id" = i64, Path, description = "Project id"), ("id" = String, Path, description = "Class id")),
    responses(
        (status = 200, body = ClassImplementationsResponse, description = "Success"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Resource not found"),
        (status = 409, body = ErrorResponse, description = "Ambiguous symbol seed"),
        (status = 503, body = ErrorResponse, description = "Index unavailable"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_class_implementations(
    State(state): State<cce_server_shared::context::SharedContext>,
    Path((project_id, id)): Path<(i64, String)>,
) -> ApiResult<ClassImplementationsResponse> {
    match relation::class_implementations(&state, project_id, &id).await {
        Ok(relations) => ApiResult::Success(ClassImplementationsResponse {
            relation: relations.stamp.meta(),
            class_id: relations.class.stable_id,
            class_name: relations.class.name,
            implemented_interfaces: relations
                .interfaces
                .into_iter()
                .map(|entity| InterfaceRelation {
                    interface_id: entity.stable_id,
                    interface_name: entity.name,
                    file_path: entity.file_path,
                })
                .collect(),
            implementing_classes: relations
                .implementors
                .into_iter()
                .map(|entity| ClassRelation {
                    class_id: entity.stable_id,
                    class_name: entity.name,
                    file_path: entity.file_path,
                    depth: 1,
                })
                .collect(),
        }),
        Err(error) => ApiResult::Error(relation_error(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chain_nodes_carry_stable_identities() {
        use cce_server_shared::services::relation::ChainNode;
        let node = ChainNode {
            entity: relation::EntityRef {
                stable_id: "sym_a".to_string(),
                name: "a".to_string(),
                file_path: "src/a.rs".to_string(),
            },
            depth: 2,
            relation_type: "call".to_string(),
            call_line: Some(7),
        };
        let mapped = relation::chain_node_wire(node);
        assert_eq!(mapped.function_id.as_deref(), Some("sym_a"));
        assert_eq!(mapped.file_path.as_deref(), Some("src/a.rs"));
        assert_eq!(mapped.call_line, Some(7));
    }
}
