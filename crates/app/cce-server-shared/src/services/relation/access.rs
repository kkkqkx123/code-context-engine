//! Relation snapshot access.

use super::error::*;
use super::filter::*;
use super::resolve::*;
use super::types::*;

use std::sync::Arc;

use cce_codegraph::CallChainQuery;
use cce_codegraph::index::snapshot_query::{SnapshotEntityQueryOps, SnapshotSymbolQueryOps};
use cce_config::RelationConfig;
use cce_orchestrator::query::RelationSearcher;
use cce_types::EntityId;

use crate::context::SharedContext;
use crate::runtime::PublishedSnapshot;

impl RelationAccess {
    /// Stamp the answer with epoch and staleness.
    pub async fn stamp(&self) -> RelationStamp {
        let info = self.runtime.get_capability_info().await;
        RelationStamp {
            relation_epoch: self.snapshot.relation_epoch,
            stale: info
                .stale
                .then(|| cce_api::models::RelationCapabilityInfo::from(&info)),
        }
    }
}

/// Resolve the snapshot, searcher and runtime, rejecting projects whose
/// relation runtime cannot serve queries.
pub(crate) async fn relation_access(
    state: &SharedContext,
    project_id: i64,
) -> Result<RelationAccess, RelationServiceError> {
    if project_id <= 0 {
        return Err(RelationServiceError::InvalidInput(
            "project_id must be positive".to_string(),
        ));
    }
    let runtime = state
        .engine
        .get_relation_runtime(project_id)
        .await
        .map_err(|error| RelationServiceError::Execution(error.to_string()))?;
    let state_code = runtime.get_state().await;
    if !state_code.can_serve_queries() {
        return Err(RelationServiceError::Unavailable {
            state: state_code,
            epoch: runtime.get_capability_info().await.relation_epoch,
        });
    }
    let Some(snapshot) = runtime.get_snapshot().await else {
        return Err(RelationServiceError::Unavailable {
            state: state_code,
            epoch: runtime.get_capability_info().await.relation_epoch,
        });
    };
    // Build the searcher from this exact snapshot so one access never
    // mixes two relation generations across snapshot and graph queries.
    let searcher = Arc::new(RelationSearcher::from_query(CallChainQuery::from_snapshot(
        Arc::clone(&snapshot.index),
    )));
    Ok(RelationAccess {
        snapshot,
        searcher,
        runtime,
    })
}

/// Resolve a symbol seed to a runtime entity id inside one snapshot.
pub(crate) fn resolve_seed_in(
    snapshot: &PublishedSnapshot,
    seed: &str,
) -> Result<EntityId, RelationServiceError> {
    let (ids, candidates) = collect_candidates(snapshot.index.as_ref(), seed);
    match ids.len() {
        1 => Ok(ids[0]),
        0 => Err(RelationServiceError::UnknownSeed(seed.to_string())),
        _ => Err(RelationServiceError::AmbiguousSeed {
            seed: seed.to_string(),
            candidates,
        }),
    }
}

/// Transport-neutral description of an entity.
pub(crate) fn entity_ref(snapshot: &PublishedSnapshot, id: EntityId) -> EntityRef {
    let index = snapshot.index.as_ref();
    EntityRef {
        stable_id: stable_id(index, id).unwrap_or_else(|| format!("entity:{}", id.0)),
        name: index
            .get_function_by_entity_id(id)
            .map(|entity| entity.name.clone())
            .unwrap_or_else(|| "Unknown".to_string()),
        file_path: index
            .get_file_path_by_entity(id)
            .unwrap_or_else(|| "Unknown".to_string()),
    }
}

/// Stable id of an entity, or `None` when the entity has no symbol key.
pub(crate) fn stable_id<I: SnapshotSymbolQueryOps>(
    index: &I,
    entity_id: EntityId,
) -> Option<String> {
    index
        .get_symbol_key_by_entity_id(entity_id)
        .map(|key| key.stable_id().0)
}

/// Load the effective relation configuration of a project.
pub(crate) async fn relation_config(
    state: &SharedContext,
    project_id: i64,
) -> Result<RelationConfig, RelationServiceError> {
    state
        .engine
        .project_registry()
        .get_or_load(project_id)
        .await
        .map(|entry| entry.config.relation.clone())
        .map_err(|error| RelationServiceError::Project(error.to_string()))
}
