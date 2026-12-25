//! Call graph queries.

use super::access::*;
use super::classification::*;
use super::error::*;
use super::filter::validate_relation_domains;
use super::stats::*;
use super::types::*;

use cce_orchestrator::query::{PathQueryOptions, RelationQueryOptions};
use cce_types::EntityId;

use crate::context::SharedContext;
use crate::runtime::RelationRuntimeState;

pub async fn resolve_entity(
    state: &SharedContext,
    project_id: i64,
    seed: &str,
) -> Result<(EntityId, EntityRef), RelationServiceError> {
    let access = relation_access(state, project_id).await?;
    let id = resolve_seed_in(&access.snapshot, seed)?;
    Ok((id, entity_ref(&access.snapshot, id)))
}

/// Find the call edges leaving one entity.
fn validate_edge_listing_options(
    options: &RelationQueryOptions,
) -> Result<(), RelationServiceError> {
    if !(1..=200).contains(&options.limit) {
        return Err(RelationServiceError::InvalidInput(
            "limit must be between 1 and 200".to_string(),
        ));
    }
    Ok(())
}

fn default_call_domains(options: &RelationQueryOptions) -> RelationQueryOptions {
    let relation_domains = if options.relation_domains.is_empty() {
        vec!["call".to_string()]
    } else {
        options.relation_domains.clone()
    };
    RelationQueryOptions {
        max_depth: options.max_depth,
        offset: options.offset,
        limit: options.limit,
        include_start: options.include_start,
        directory_prefix: options.directory_prefix.clone(),
        exclude_content_types: options.exclude_content_types.clone(),
        excluded_files: options.excluded_files.clone(),
        relation_domains,
        include_external: options.include_external,
    }
}

pub async fn callees(
    state: &SharedContext,
    project_id: i64,
    seed: &str,
    options: &RelationQueryOptions,
) -> Result<CallEdges, RelationServiceError> {
    validate_edge_listing_options(options)?;
    let options = default_call_domains(options);
    validate_relation_domains(&options.relation_domains)?;
    let access = relation_access(state, project_id).await?;
    let entity_id = resolve_seed_in(&access.snapshot, seed)?;
    let filtered = access.searcher.filter_callees(entity_id, &options);
    let total = filtered.len();
    let items = filtered
        .into_iter()
        .skip(options.offset)
        .take(options.limit)
        .map(|relation| describe_edge(&access.snapshot, relation))
        .collect();
    Ok(CallEdges {
        subject: entity_ref(&access.snapshot, entity_id),
        total,
        items,
        stamp: access.stamp().await,
    })
}

/// Find the call edges entering one entity.
pub async fn callers(
    state: &SharedContext,
    project_id: i64,
    seed: &str,
    options: &RelationQueryOptions,
) -> Result<CallEdges, RelationServiceError> {
    validate_edge_listing_options(options)?;
    let options = default_call_domains(options);
    validate_relation_domains(&options.relation_domains)?;
    let access = relation_access(state, project_id).await?;
    let entity_id = resolve_seed_in(&access.snapshot, seed)?;
    let filtered = access.searcher.filter_callers(entity_id, &options);
    let total = filtered.len();
    let items = filtered
        .into_iter()
        .skip(options.offset)
        .take(options.limit)
        .map(|relation| describe_edge(&access.snapshot, relation))
        .collect();
    Ok(CallEdges {
        subject: entity_ref(&access.snapshot, entity_id),
        total,
        items,
        stamp: access.stamp().await,
    })
}

/// Traverse the call chain of one entity in the requested direction.
///
/// The project relation configuration gates the query and clamps the requested
/// depth, so both transports observe the same limits.
pub async fn call_chain(
    state: &SharedContext,
    project_id: i64,
    seed: &str,
    direction: CallDirection,
    options: RelationQueryOptions,
) -> Result<CallChainPage, RelationServiceError> {
    validate_edge_listing_options(&options)?;
    if options.max_depth == 0 {
        return Err(RelationServiceError::InvalidInput(
            "max_depth must be at least 1".to_string(),
        ));
    }
    let options = default_call_domains(&options);
    validate_relation_domains(&options.relation_domains)?;
    let access = relation_access(state, project_id).await?;
    let config = relation_config(state, project_id).await?;
    if !config.index.resolve_call_chains {
        return Err(RelationServiceError::Unavailable {
            state: RelationRuntimeState::Disabled,
            epoch: access.snapshot.relation_epoch,
        });
    }
    let entity_id = resolve_seed_in(&access.snapshot, seed)?;
    let clamped = options.max_depth.min(config.max_call_depth);
    let options = options.with_max_depth(clamped);
    let nodes = match direction {
        CallDirection::Forward => access.searcher.query_forward(entity_id, &options),
        CallDirection::Backward => access.searcher.query_backward(entity_id, &options),
    }
    .map_err(|error| RelationServiceError::Execution(error.to_string()))?;
    let total = nodes.len();
    let items = nodes
        .into_iter()
        .skip(options.offset)
        .take(options.limit)
        .map(|node| ChainNode {
            entity: entity_ref(&access.snapshot, node.function_id),
            depth: node.depth,
            relation_type: node.relation_type.to_string(),
            call_line: node.call_line,
        })
        .collect();
    Ok(CallChainPage {
        function: entity_ref(&access.snapshot, entity_id),
        max_depth: clamped,
        total,
        items,
        stamp: access.stamp().await,
    })
}

/// Find the shortest call path between two seeds.
pub async fn call_path(
    state: &SharedContext,
    project_id: i64,
    start_seed: &str,
    end_seed: &str,
    max_depth: usize,
) -> Result<CallPath, RelationServiceError> {
    if max_depth == 0 {
        return Err(RelationServiceError::InvalidInput(
            "max_depth must be at least 1".to_string(),
        ));
    }
    let access = relation_access(state, project_id).await?;
    let config = relation_config(state, project_id).await?;
    if !config.index.resolve_call_chains {
        return Err(RelationServiceError::Unavailable {
            state: RelationRuntimeState::Disabled,
            epoch: access.snapshot.relation_epoch,
        });
    }
    let start = resolve_seed_in(&access.snapshot, start_seed)?;
    let end = resolve_seed_in(&access.snapshot, end_seed)?;
    let options = PathQueryOptions::new().with_max_depth(max_depth.min(config.max_call_depth));
    let path = access
        .searcher
        .find_path(start, end, &options)
        .map_err(|error| RelationServiceError::Execution(error.to_string()))?
        .map(|nodes| {
            nodes
                .into_iter()
                .map(|node| ChainNode {
                    entity: entity_ref(&access.snapshot, node.function_id),
                    depth: node.depth,
                    relation_type: node.relation_type.to_string(),
                    call_line: node.call_line,
                })
                .collect()
        });
    Ok(CallPath {
        start: entity_ref(&access.snapshot, start),
        end: entity_ref(&access.snapshot, end),
        path,
        stamp: access.stamp().await,
    })
}

/// Describe the edge endpoint a listing is about: the callee for callees,
/// the caller for callers. Shared by the HTTP and MCP relation surfaces so
/// both render identical call nodes. Unresolved external targets carry no
/// fake project file path or synthetic function id.
pub fn edge_node(edge: &CallEdge, callers: bool) -> cce_api::models::CallChainNode {
    let primary = if callers {
        Some(&edge.caller)
    } else {
        edge.callee.as_ref()
    };
    match primary {
        Some(entity) => cce_api::models::CallChainNode {
            function_id: Some(entity.stable_id.clone()),
            function_name: entity.name.clone(),
            file_path: if entity.file_path.is_empty() || entity.file_path == "Unknown" {
                None
            } else {
                Some(entity.file_path.clone())
            },
            is_external: edge.is_external,
            depth: 1,
            relation_type: edge.relation_type.clone(),
            call_line: Some(edge.start_line as usize + 1),
        },
        None => cce_api::models::CallChainNode {
            function_id: None,
            function_name: edge.target_name.clone(),
            file_path: None,
            is_external: true,
            depth: 1,
            relation_type: edge.relation_type.clone(),
            call_line: Some(edge.start_line as usize + 1),
        },
    }
}

/// Convert a traversed chain node onto its wire shape.
pub fn chain_node_wire(node: ChainNode) -> cce_api::models::CallChainNode {
    let file_path = if node.entity.file_path.is_empty() || node.entity.file_path == "Unknown" {
        None
    } else {
        Some(node.entity.file_path)
    };
    cce_api::models::CallChainNode {
        function_id: Some(node.entity.stable_id),
        function_name: node.entity.name,
        file_path,
        is_external: false,
        depth: node.depth,
        relation_type: node.relation_type,
        call_line: node.call_line,
    }
}
