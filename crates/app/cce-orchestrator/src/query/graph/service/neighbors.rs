//! Neighbour lookup.

use super::types::*;

use cce_codegraph::index::snapshot_query::SnapshotRelationQueryOps;
use cce_types::EntityId;

use crate::query::graph::service::GraphService;

impl GraphService {
    /// Direct neighbors of one entity with their edges.
    pub(crate) fn neighbors(
        &self,
        entity: EntityId,
        direction: GraphDirection,
    ) -> Vec<(EntityId, (EntityId, cce_types::ResolvedRelation))> {
        let mut out = Vec::new();
        if direction == GraphDirection::Forward || direction == GraphDirection::Both {
            for relation in self.searcher.get_callees(entity) {
                if let Some(target) = relation.callee_id {
                    out.push((target, (entity, relation)));
                } else {
                    // External targets become synthetic nodes keyed by name.
                    out.push((entity, (entity, relation)));
                }
            }
        }
        if direction == GraphDirection::Backward || direction == GraphDirection::Both {
            let index = self.searcher.query().index();
            for relation in index.get_relations_to_entity(entity) {
                out.push((relation.caller, (relation.caller, relation)));
            }
        }
        out
    }
}
