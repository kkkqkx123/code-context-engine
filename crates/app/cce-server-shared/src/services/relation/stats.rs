//! Classification and count queries.

use super::access::*;
use super::classification::*;
use super::error::*;
use super::types::*;

use cce_codegraph::index::snapshot_query::{
    SnapshotEntityQueryOps, SnapshotFileQueryOps, SnapshotRelationQueryOps,
};
use cce_types::{EntityId, ExternalCallType, ResolvedRelation};

use crate::context::SharedContext;
use crate::runtime::PublishedSnapshot;

pub async fn classification_relation_details(
    state: &SharedContext,
    project_id: i64,
    category: ClassificationCategory,
    limit: usize,
) -> Result<(Vec<cce_api::models::ClassificationRelation>, i64), RelationServiceError> {
    let access = relation_access(state, project_id).await?;
    let probe = category.into_probe();
    let relations = access
        .snapshot
        .index
        .get_relations_by_classification(&probe);
    let matches = |external: Option<&ExternalCallType>| {
        external
            .map(|value| std::mem::discriminant(value) == std::mem::discriminant(&probe))
            .unwrap_or(false)
    };
    let details = relations
        .into_iter()
        .filter(|relation| matches(relation.external_type.as_ref()))
        .take(limit)
        .map(|relation| {
            let caller = entity_ref(&access.snapshot, relation.caller);
            let relation_type = serde_json::to_value(relation.relation_type)
                .ok()
                .and_then(|value| value.as_str().map(str::to_string))
                .unwrap_or_default();
            let external_target = match relation.external_type.as_ref() {
                Some(ExternalCallType::StandardLibrary { library }) => Some(library.clone()),
                Some(ExternalCallType::ExternalLibrary { package })
                | Some(ExternalCallType::DevDependency { package })
                | Some(ExternalCallType::LocalDependency { package }) => Some(package.clone()),
                Some(ExternalCallType::Unknown { raw_target }) => Some(raw_target.clone()),
                None => None,
            };
            cce_api::models::ClassificationRelation {
                caller_stable_id: caller.stable_id,
                caller_name: caller.name,
                caller_file_path: caller.file_path,
                callee_stable_id: relation
                    .callee_id
                    .map(|id| entity_ref(&access.snapshot, id).stable_id),
                callee_name: relation.callee_name,
                relation_type,
                classification: category.label().to_string(),
                external_target,
                is_external: relation.is_external,
                call_line: relation.span.start_position.row + 1,
                overload_signature: relation.overload_signature,
                call_frequency: relation.call_frequency,
            }
        })
        .collect();
    Ok((details, access.snapshot.relation_epoch))
}

/// Counts of resolved relations grouped by external classification.
pub async fn classification_stats(
    state: &SharedContext,
    project_id: i64,
) -> Result<ClassificationStats, RelationServiceError> {
    let access = relation_access(state, project_id).await?;
    let stats_map = access.snapshot.index.get_classification_stats();
    let total: usize = stats_map.values().sum();
    let stats = stats_map
        .into_iter()
        .map(|(category, count)| {
            let label = match category {
                ExternalCallType::StandardLibrary { .. } => ClassificationCategory::Stdlib,
                ExternalCallType::ExternalLibrary { .. } => ClassificationCategory::External,
                ExternalCallType::DevDependency { .. } => ClassificationCategory::Dev,
                ExternalCallType::LocalDependency { .. } => ClassificationCategory::Local,
                ExternalCallType::Unknown { .. } => ClassificationCategory::Unknown,
            };
            (label.label().to_string(), count)
        })
        .collect();
    Ok(ClassificationStats {
        stats,
        total,
        relation_epoch: access.snapshot.relation_epoch,
    })
}

/// Entity and relation counts of the project's most recent relation snapshot.
///
/// The orchestration snapshot is preferred because it is the source the index
/// pipeline last published; the process-local runtime is the fallback used
/// before that snapshot is wired.
pub async fn published_relation_counts(
    state: &SharedContext,
    project_id: i64,
) -> Option<(usize, usize)> {
    if let Ok(orchestrator) = state.engine.get_orchestrator(project_id).await {
        let orchestrator = orchestrator.lock().await;
        if let Some(snapshot) = orchestrator.get_published_relation_snapshot() {
            return Some((
                snapshot.function_count(),
                snapshot.resolved_relation_count(),
            ));
        }
    }
    let runtime = state.engine.get_relation_runtime(project_id).await.ok()?;
    let snapshot = runtime.get_snapshot().await?;
    Some((snapshot.entity_count(), snapshot.relation_count()))
}

/// Project path of an entity, read from the served relation snapshot.
pub async fn entity_file_path(
    state: &SharedContext,
    project_id: i64,
    entity_id: EntityId,
) -> Option<String> {
    if let Ok(orchestrator) = state.engine.get_orchestrator(project_id).await {
        let orchestrator = orchestrator.lock().await;
        if let Some(snapshot) = orchestrator.get_published_relation_snapshot()
            && let Some(path) = snapshot.get_file_path_by_entity(entity_id)
        {
            return Some(path);
        }
    }
    let runtime = state.engine.get_relation_runtime(project_id).await.ok()?;
    let snapshot = runtime.get_snapshot().await?;
    snapshot.index.get_file_path_by_entity(entity_id)
}

/// Number of resolved relations originating in one file.
pub async fn file_relation_count(
    state: &SharedContext,
    project_id: i64,
    file_path: &str,
) -> Option<usize> {
    if let Ok(orchestrator) = state.engine.get_orchestrator(project_id).await {
        let orchestrator = orchestrator.lock().await;
        if let Some(snapshot) = orchestrator.get_published_relation_snapshot() {
            return Some(
                snapshot
                    .get_resolved_relations_by_file(file_path)
                    .iter()
                    .map(|(_, edges)| edges.len())
                    .sum(),
            );
        }
    }
    let runtime = state.engine.get_relation_runtime(project_id).await.ok()?;
    let snapshot = runtime.get_snapshot().await?;
    Some(
        snapshot
            .index
            .get_resolved_relations_by_file(file_path)
            .iter()
            .map(|(_, edges)| edges.len())
            .sum(),
    )
}

/// Describe one resolved edge with endpoint identities.
pub(crate) fn describe_edge(snapshot: &PublishedSnapshot, relation: ResolvedRelation) -> CallEdge {
    CallEdge {
        caller: entity_ref(snapshot, relation.caller),
        callee: relation.callee_id.map(|id| entity_ref(snapshot, id)),
        target_name: relation.callee_name,
        relation_type: relation.relation_type.to_string(),
        is_external: relation.is_external,
        start_line: relation.span.start_position.row as u32,
    }
}

/// Resolve symbol-key stable IDs for metadata entity ids from the relation snapshot.
///
/// Returns an empty map when the relation snapshot is unavailable so callers can
/// omit the optional field instead of inventing a placeholder identifier.
pub async fn stable_symbol_ids(
    state: &SharedContext,
    project_id: i64,
    entity_ids: &[i64],
) -> std::collections::HashMap<i64, String> {
    let Ok(access) = relation_access(state, project_id).await else {
        return std::collections::HashMap::new();
    };
    entity_ids
        .iter()
        .filter(|id| **id >= 0)
        .filter_map(|id| {
            let entity_id = EntityId(*id as u64);
            stable_id(access.snapshot.index.as_ref(), entity_id).map(|sid| (*id, sid))
        })
        .collect()
}
