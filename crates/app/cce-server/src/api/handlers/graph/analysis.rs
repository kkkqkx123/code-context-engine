//! Graph analysis handlers over the relation snapshot.
//!
//! Every handler decodes its wire parameters and delegates to the shared graph
//! service; only response mapping stays here.

use cce_api::models::{
    CyclesQuery, EntityImpactQuery, ErrorResponse, GraphCycle, GraphCyclesResponse, GraphDirection,
    GraphEntityImpactResponse, GraphImpactResponse, GraphLevel, GraphModuleResponse,
    GraphStructuralResponse, ImpactQuery, ModuleQuery, ModuleRelation, PageMeta, StructuralQuery,
    StructuralRelation,
};
use cce_server_shared::services::graph::{self, ImpactScope};
use cce_types::error_codes;

use crate::api::extract::{Path, Query as QueryParams};
use crate::api::response::{ApiResult, relation_error};
use axum::extract::State;

/// Handle file impact request.
#[utoipa::path(
    get, path = "/api/project/{project_id}/graph/impact", tag = "Graph",
    params(ImpactQuery, ("project_id" = i64, Path, description = "Project id")),
    responses(
        (status = 200, body = GraphImpactResponse, description = "Success"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Resource not found"),
        (status = 503, body = ErrorResponse, description = "Index unavailable"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_graph_impact(
    State(state): State<cce_server_shared::context::SharedContext>,
    Path(project_id): Path<i64>,
    QueryParams(params): QueryParams<ImpactQuery>,
) -> ApiResult<GraphImpactResponse> {
    match graph::file_impact(&state, project_id, &params.file).await {
        Ok(impact) => ApiResult::Success(GraphImpactResponse {
            relation: impact.stamp.meta(),
            changed_file: impact.changed,
            direct_dependents: impact.direct_dependents,
            indirect_dependents: impact.indirect_dependents,
            impact_score: impact.impact_score,
        }),
        Err(error) => ApiResult::Error(relation_error(error)),
    }
}

/// Handle entity impact request.
///
/// Reports which entities break when one entity changes, split into disjoint
/// first-hop callers and deeper callers.
#[utoipa::path(
    get, path = "/api/project/{project_id}/graph/entity-impact", tag = "Graph",
    params(EntityImpactQuery, ("project_id" = i64, Path, description = "Project id")),
    responses(
        (status = 200, body = GraphEntityImpactResponse, description = "Success"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Resource not found"),
        (status = 503, body = ErrorResponse, description = "Index unavailable"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_graph_entity_impact(
    State(state): State<cce_server_shared::context::SharedContext>,
    Path(project_id): Path<i64>,
    QueryParams(params): QueryParams<EntityImpactQuery>,
) -> ApiResult<GraphEntityImpactResponse> {
    let scope = match params.scope {
        GraphLevel::Entity => ImpactScope::Entity,
        GraphLevel::File => ImpactScope::File,
    };
    match graph::entity_impact(
        &state,
        project_id,
        &params.entity_id,
        params.max_depth,
        scope,
    )
    .await
    {
        Ok(impact) => ApiResult::Success(GraphEntityImpactResponse {
            relation: impact.stamp.meta(),
            changed_entity: impact.changed,
            direct_dependents: impact.direct_dependents,
            indirect_dependents: impact.indirect_dependents,
            impact_score: impact.impact_score,
        }),
        Err(error) => ApiResult::Error(relation_error(error)),
    }
}

/// Handle dependency cycle request.
///
/// Reports cycles in the call graph (`level=entity`) or in the file dependency
/// graph (`level=file`).
#[utoipa::path(
    get, path = "/api/project/{project_id}/graph/cycles", tag = "Graph",
    params(CyclesQuery, ("project_id" = i64, Path, description = "Project id")),
    responses(
        (status = 200, body = GraphCyclesResponse, description = "Success"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Resource not found"),
        (status = 503, body = ErrorResponse, description = "Index unavailable"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_graph_cycles(
    State(state): State<cce_server_shared::context::SharedContext>,
    Path(project_id): Path<i64>,
    QueryParams(params): QueryParams<CyclesQuery>,
) -> ApiResult<GraphCyclesResponse> {
    let file_level = params.level == GraphLevel::File;
    match graph::cycles(&state, project_id, file_level, params.limit).await {
        Ok(report) => ApiResult::Success(GraphCyclesResponse {
            relation: report.stamp.meta(),
            level: params.level,
            cycles: report
                .cycles
                .into_iter()
                .map(|members| GraphCycle { members })
                .collect(),
            page: PageMeta {
                total: None,
                returned: report.returned_cycles,
                truncated: report.truncated,
            },
        }),
        Err(error) => ApiResult::Error(relation_error(error)),
    }
}

/// Handle structural / frontend relation request.
///
/// Typed access to the relation families that the generic `domains` filter can
/// only approximate: Rust trait bounds and the markup relation set (element
/// containment, event callbacks, parameter bindings, template references).
#[utoipa::path(
    get, path = "/api/project/{project_id}/graph/structural", tag = "Graph",
    params(StructuralQuery, ("project_id" = i64, Path, description = "Project id")),
    responses(
        (status = 200, body = GraphStructuralResponse, description = "Success"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Resource not found"),
        (status = 503, body = ErrorResponse, description = "Index unavailable"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_graph_structural(
    State(state): State<cce_server_shared::context::SharedContext>,
    Path(project_id): Path<i64>,
    QueryParams(params): QueryParams<StructuralQuery>,
) -> ApiResult<GraphStructuralResponse> {
    use cce_orchestrator::query::{StructuralDirection, StructuralKind};

    let Some(kind) = StructuralKind::parse(params.kind.as_str()) else {
        return ApiResult::Error(ErrorResponse::new(
            error_codes::INVALID_REQUEST,
            format!(
                "unknown kind '{}'; expected one of: {}",
                params.kind,
                StructuralKind::labels().join(", ")
            ),
        ));
    };
    let direction = match params.direction {
        GraphDirection::Out => StructuralDirection::Outgoing,
        GraphDirection::In => StructuralDirection::Incoming,
        GraphDirection::Both => {
            return ApiResult::Error(ErrorResponse::new(
                error_codes::INVALID_REQUEST,
                "direction must be out or in".to_string(),
            ));
        }
    };
    match graph::structural(
        &state,
        project_id,
        &params.entity_id,
        kind,
        direction,
        params.limit,
    )
    .await
    {
        Ok(view) => ApiResult::Success(GraphStructuralResponse {
            relation: view.stamp.meta(),
            kind: params.kind,
            direction: params.direction,
            relations: view
                .relations
                .into_iter()
                .map(|relation| StructuralRelation {
                    entity_id: relation.entity_id,
                    label: relation.label,
                    relation: relation.relation,
                    domain: relation.domain,
                    source_file: relation.source_file,
                })
                .collect(),
            total_relations: view.total_relations,
            truncated: view.truncated,
        }),
        Err(error) => ApiResult::Error(relation_error(error)),
    }
}

/// Handle file module relations request.
///
/// Reports what a file pulls in (module-level imports/uses), what it exposes
/// (exports), and which files reach into it.
#[utoipa::path(
    get, path = "/api/project/{project_id}/graph/module", tag = "Graph",
    params(ModuleQuery, ("project_id" = i64, Path, description = "Project id")),
    responses(
        (status = 200, body = GraphModuleResponse, description = "Success"),
        (status = 400, body = ErrorResponse, description = "Invalid request"),
        (status = 404, body = ErrorResponse, description = "Resource not found"),
        (status = 503, body = ErrorResponse, description = "Index unavailable"),
        (status = 500, body = ErrorResponse, description = "Internal error")
    )
)]
pub async fn handle_graph_module(
    State(state): State<cce_server_shared::context::SharedContext>,
    Path(project_id): Path<i64>,
    QueryParams(params): QueryParams<ModuleQuery>,
) -> ApiResult<GraphModuleResponse> {
    match graph::module(&state, project_id, &params.file).await {
        Ok(module) => ApiResult::Success(GraphModuleResponse {
            relation: module.stamp.meta(),
            file: module.file,
            exports: module.exports,
            caller_files: module.caller_files,
            imports: module
                .imports
                .into_iter()
                .map(|relation| ModuleRelation {
                    entity_id: relation.entity_id,
                    target: relation.target,
                    relation: relation.relation,
                    domain: relation.domain,
                })
                .collect(),
        }),
        Err(error) => ApiResult::Error(relation_error(error)),
    }
}
