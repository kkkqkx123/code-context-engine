//! Neighbour scoring.

use super::super::annotation::ExpansionOrigin;
use super::super::expansion_scoring::expansion_score;
use super::super::relation_searcher::RelationSearcher;
use cce_codegraph::index::snapshot_query::{SnapshotEntityQueryOps, SnapshotRelationQueryOps};

pub use super::super::expansion_scoring::ExpansionScoring;

pub(crate) fn scored_neighbour(
    searcher: &RelationSearcher,
    relation: &cce_types::ResolvedRelation,
    neighbour: cce_types::EntityId,
    seed: f32,
    query_terms: &[String],
    scoring: ExpansionScoring,
) -> f32 {
    let name = searcher
        .query()
        .index()
        .get_function_by_entity_id(neighbour)
        .map(|entity| entity.name)
        .unwrap_or_default();
    let fan_in = searcher
        .query()
        .index()
        .get_callers_by_callee_entity(neighbour)
        .len();
    expansion_score(relation, seed, &name, query_terms, fan_in, scoring)
}

/// Overlap ratio between a seed entity span and the hit row range.
pub(crate) fn seed_overlap_ratio(
    entity_id: cce_types::EntityId,
    first_row: usize,
    last_row: usize,
    snapshot: &cce_codegraph::LayeredSnapshotIndex,
) -> f32 {
    use cce_codegraph::index::snapshot_query::SnapshotEntityQueryOps;
    let Some(entity) = snapshot.get_function_by_entity_id(entity_id) else {
        return 0.0;
    };
    let start = entity.span.start_position.row;
    let end = entity.span.end_position.row.max(start);
    let len = (end - start + 1).max(1) as f32;
    overlap_len(entity_id, first_row, last_row, snapshot) as f32 / len
}

/// Overlap length between an entity span and the hit row range.
pub(crate) fn span_len(
    entity_id: cce_types::EntityId,
    snapshot: &cce_codegraph::LayeredSnapshotIndex,
) -> u64 {
    use cce_codegraph::index::snapshot_query::SnapshotEntityQueryOps;
    snapshot
        .get_function_by_entity_id(entity_id)
        .map(|entity| entity.span.end_byte.saturating_sub(entity.span.start_byte) as u64)
        .unwrap_or(u64::MAX)
}

pub(crate) fn overlap_len(
    entity_id: cce_types::EntityId,
    first_row: usize,
    last_row: usize,
    snapshot: &cce_codegraph::LayeredSnapshotIndex,
) -> usize {
    use cce_codegraph::index::snapshot_query::SnapshotEntityQueryOps;
    let Some(entity) = snapshot.get_function_by_entity_id(entity_id) else {
        return 0;
    };
    let start = entity.span.start_position.row;
    let end = entity.span.end_position.row.max(start);
    let overlap_start = start.max(first_row);
    let overlap_end = end.min(last_row);
    if overlap_end >= overlap_start {
        overlap_end - overlap_start + 1
    } else {
        0
    }
}

/// What one expansion unit is built from: the neighbour identity plus the
/// caller file holding the callsite span. Groups the snippet arguments so
/// the builder stays within the argument-count guideline.
pub(crate) struct SnippetParts<'a> {
    pub(crate) entity_id: cce_types::EntityId,
    pub(crate) name: String,
    pub(crate) caller_file: &'a str,
    pub(crate) origin: ExpansionOrigin,
    pub(crate) edge_label: &'a str,
}

/// Resolve a neighbour's display name: snapshot entity name first, then the
/// caller-supplied fallback (the forward edge's callee name), then a bare
/// entity marker so units never render nameless.
pub(crate) fn neighbour_name(
    searcher: &RelationSearcher,
    entity_id: cce_types::EntityId,
    fallback: Option<&str>,
) -> String {
    if let Some(entity) = searcher
        .query()
        .index()
        .get_function_by_entity_id(entity_id)
        && !entity.name.is_empty()
    {
        return entity.name;
    }
    match fallback {
        Some(name) if !name.is_empty() => name.to_string(),
        _ => format!("entity:{}", entity_id.0),
    }
}

/// Edge metadata with its resolved ordering score for snippet construction.
pub(crate) struct ScoredEdge<'a> {
    pub(crate) relation: &'a cce_types::ResolvedRelation,
    pub(crate) score: f32,
}
