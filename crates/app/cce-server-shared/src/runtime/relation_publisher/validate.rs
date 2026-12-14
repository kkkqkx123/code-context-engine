//! Snapshot integrity and delta validation.

use super::*;

use cce_codegraph::index::RelationIndexView;
use cce_types::{CanonicalSnapshotArtifact, SnapshotDelta};

use super::super::SnapshotIntegrity;

impl ServerRelationSnapshotPublisher {
    pub(crate) fn integrity(artifact: &CanonicalSnapshotArtifact) -> SnapshotIntegrity {
        let counts = artifact.counts();
        if counts.files == 0
            && counts.entities == 0
            && counts.relations == 0
            && counts.dependencies == 0
        {
            SnapshotIntegrity::Empty
        } else {
            SnapshotIntegrity::Full
        }
    }

    /// Scoped validation for an incremental delta against its (already
    /// validated) base. Cost is bounded by the delta's own surface instead of
    /// the project size, covering every failure class a delta can introduce:
    ///
    /// 1. Added relations: the caller and any internal target must resolve to
    ///    an entity of the base or of the delta's added entities (no dangling
    ///    internal targets).
    /// 2. Removed entities: every surviving edge pointing at a removed entity
    ///    must be scheduled for removal in `removed_relations`, so the merged
    ///    graph has no dangling references. `compute_delta`'s reverse-index
    ///    pass guarantees this contract; this check pins it.
    ///
    /// The base itself is trusted (it was validated when it was published), so
    /// the untouched portion of the graph is not re-walked. `base` may be the
    /// concrete materialized index or the layered view of the cached state at
    /// `delta.base_epoch` (base + accumulated deltas); both expose the same
    /// entity/relation surface through [`RelationIndexView`].
    pub(crate) fn validate_delta_scoped<V: RelationIndexView>(
        base: &V,
        delta: &SnapshotDelta,
    ) -> Result<(), String> {
        use std::collections::HashSet;

        let added_ids: HashSet<cce_types::EntityId> = delta
            .added_entities
            .iter()
            .map(|added| added.entity.id)
            .collect();

        for relation in &delta.added_relations {
            if !base.function_contains(relation.caller) && !added_ids.contains(&relation.caller) {
                return Err(format!(
                    "delta added relation has unknown caller {}",
                    relation.caller.0
                ));
            }
            if let Some(callee_id) = relation.callee_id
                && !base.function_contains(callee_id)
                && !added_ids.contains(&callee_id)
            {
                return Err(format!(
                    "delta added relation references missing internal target {}",
                    callee_id.0
                ));
            }
        }

        let removed_set: HashSet<cce_types::EntityId> =
            delta.removed_entities.iter().copied().collect();
        let scheduled: HashSet<(cce_types::EntityId, cce_types::EntityId)> = delta
            .removed_relations
            .iter()
            .filter_map(|relation| relation.callee_id.map(|callee| (relation.caller, callee)))
            .collect();
        for removed_id in &delta.removed_entities {
            for relation in Self::relations_to_entity(base, *removed_id) {
                if removed_set.contains(&relation.caller)
                    || scheduled.contains(&(relation.caller, *removed_id))
                {
                    continue;
                }
                return Err(format!(
                    "removed entity {} is still referenced by caller {} without a scheduled removal",
                    removed_id.0, relation.caller.0
                ));
            }
        }

        Ok(())
    }

    /// Resolved relations targeting `callee` through the view's merged state
    /// (reverse-lookup equivalent of `RelationQueryOps::get_relations_to_entity`
    /// over a [`RelationIndexView`]).
    pub(crate) fn relations_to_entity<V: RelationIndexView>(
        base: &V,
        callee: cce_types::EntityId,
    ) -> Vec<cce_types::ResolvedRelation> {
        let mut result = Vec::new();
        for caller in base.callers_of(callee) {
            if let Some(relations) = base.relations_of(caller) {
                for relation in relations {
                    if relation.callee_id == Some(callee) {
                        result.push(relation);
                    }
                }
            }
        }
        result
    }
}
