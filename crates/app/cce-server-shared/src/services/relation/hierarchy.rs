//! Hierarchy queries.

use super::access::*;
use super::error::*;
use super::types::*;

use cce_codegraph::index::snapshot_query::SnapshotEntityQueryOps;
use cce_orchestrator::query::RelationSearcher;
use cce_types::EntityId;

use crate::context::SharedContext;

pub async fn class_hierarchy(
    state: &SharedContext,
    project_id: i64,
    seed: &str,
) -> Result<ClassHierarchy, RelationServiceError> {
    let access = relation_access(state, project_id).await?;
    let entity_id = resolve_seed_in(&access.snapshot, seed)?;
    let tree = access
        .searcher
        .get_inheritance_tree(entity_id, RelationSearcher::INHERITANCE_MAX_DEPTH);
    let describe = |entries: Vec<(EntityId, usize)>| {
        entries
            .into_iter()
            .map(|(id, depth)| (entity_ref(&access.snapshot, id), depth))
            .collect::<Vec<_>>()
    };
    Ok(ClassHierarchy {
        class: entity_ref(&access.snapshot, entity_id),
        ancestors: describe(tree.ancestors),
        descendants: describe(tree.descendants),
        stamp: access.stamp().await,
    })
}

/// Interface implementation relations of a class.
pub async fn class_implementations(
    state: &SharedContext,
    project_id: i64,
    seed: &str,
) -> Result<ClassImplementations, RelationServiceError> {
    let access = relation_access(state, project_id).await?;
    let entity_id = resolve_seed_in(&access.snapshot, seed)?;
    let interfaces = access
        .searcher
        .get_implemented_interfaces(entity_id)
        .into_iter()
        .map(|id| entity_ref(&access.snapshot, id))
        .collect();
    let implementors = access
        .searcher
        .get_implementing_classes(entity_id)
        .into_iter()
        .map(|id| entity_ref(&access.snapshot, id))
        .collect();
    Ok(ClassImplementations {
        class: entity_ref(&access.snapshot, entity_id),
        interfaces,
        implementors,
        stamp: access.stamp().await,
    })
}

/// Detail view of one entity.
pub async fn function_detail(
    state: &SharedContext,
    project_id: i64,
    seed: &str,
) -> Result<FunctionDetail, RelationServiceError> {
    let access = relation_access(state, project_id).await?;
    let entity_id = resolve_seed_in(&access.snapshot, seed)?;
    let entity = access
        .snapshot
        .index
        .get_function_by_entity_id(entity_id)
        .ok_or_else(|| RelationServiceError::UnknownSeed(seed.to_string()))?;
    let (start_line, end_line) = entity
        .span
        .line_range_opt()
        .map(|(start, end)| (start as u32, end as u32))
        .unwrap_or_else(|| {
            (
                (entity.span.start_position.row as u32).saturating_add(1),
                (entity.span.end_position.row as u32).saturating_add(1),
            )
        });
    let detail = FunctionDetail {
        entity: entity_ref(&access.snapshot, entity_id),
        signature: entity.signature.clone(),
        start_line,
        end_line,
        doc_comment: entity.doc_comment.clone(),
        stamp: access.stamp().await,
    };
    Ok(detail)
}
