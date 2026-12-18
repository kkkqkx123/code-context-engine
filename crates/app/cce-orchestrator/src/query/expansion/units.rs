//! Expansion unit builders.

use super::scoring::*;
use super::shaping::*;
use super::snippet::*;
use std::path::Path;

use cce_storage_common::source::{SourceFileCache, read_source_lines_cached};

use super::super::annotation::ExpandedUnit;
use super::super::relation_searcher::RelationSearcher;
use cce_codegraph::index::snapshot_query::SnapshotEntityQueryOps;

pub(crate) fn snippet_unit(
    searcher: &RelationSearcher,
    project_root: &Path,
    cache: &mut SourceFileCache,
    parts: SnippetParts<'_>,
    edge: ScoredEdge<'_>,
    shaping: ExpansionShaping,
) -> Option<ExpandedUnit> {
    let ScoredEdge { relation, score } = edge;
    if relation.relation_type.is_call()
        && relation.span.is_available()
        && let Some(unit) = callsite_window_unit(
            project_root,
            cache,
            &parts,
            relation,
            score,
            shaping.clone(),
        )
    {
        return Some(unit);
    }
    full_body_unit(
        searcher,
        project_root,
        cache,
        &parts,
        relation,
        score,
        shaping,
    )
}

/// Read the callsite window around an edge's source span as an annotator
/// unit.
///
/// The anchor covers the whole call span (multi-line calls included) plus
/// context lines on each side, read from the caller file. Returns `None`
/// when the window cannot be read; vanished files are the annotator's
/// downgrade path, not an error here. Windows render without the excerpt
/// attribute: the narrow line range together with the edge label already
/// identifies them as slices.
pub(crate) fn callsite_window_unit(
    project_root: &Path,
    cache: &mut SourceFileCache,
    parts: &SnippetParts<'_>,
    relation: &cce_types::ResolvedRelation,
    score: f32,
    shaping: ExpansionShaping,
) -> Option<ExpandedUnit> {
    let anchor_start = relation.span.start_position.row;
    let anchor_end = relation.span.end_position.row.max(anchor_start);
    let start_row = anchor_start
        .saturating_sub(shaping.context_lines)
        .min(u32::MAX as usize) as u32;
    let end_row = anchor_end
        .saturating_add(shaping.context_lines)
        .min(u32::MAX as usize) as u32;
    let code = read_source_lines_cached(
        cache,
        Some(project_root),
        parts.caller_file,
        start_row,
        end_row,
    )?;
    if code.trim().is_empty() {
        return None;
    }
    Some(
        ExpandedUnit::new(
            code,
            parts.caller_file.to_string(),
            start_row + 1,
            end_row + 1,
            parts.name.clone(),
        )
        .with_expansion(parts.origin, parts.edge_label)
        .with_entity_id(parts.entity_id)
        .with_relation_type(relation.relation_type)
        .with_external(relation.is_external)
        .with_stdlib(relation.is_stdlib())
        .with_score(score)
        .with_window(true),
    )
}

/// Read one entity's full definition span as an annotator unit.
///
/// Returns `None` when the entity has no snapshot metadata or its source
/// cannot be read; vanished files are the annotator's downgrade path, not an
/// error here.
pub(crate) fn full_body_unit(
    searcher: &RelationSearcher,
    project_root: &Path,
    cache: &mut SourceFileCache,
    parts: &SnippetParts<'_>,
    relation: &cce_types::ResolvedRelation,
    score: f32,
    shaping: ExpansionShaping,
) -> Option<ExpandedUnit> {
    let snapshot = searcher.query().index();
    let entity = snapshot.get_function_by_entity_id(parts.entity_id)?;
    let file_path = snapshot.get_file_path_by_entity(parts.entity_id)?;
    let start_row = entity.span.start_position.row as u32;
    let end_row = entity
        .span
        .end_position
        .row
        .max(entity.span.start_position.row) as u32;
    let code = read_source_lines_cached(cache, Some(project_root), &file_path, start_row, end_row)?;
    if code.trim().is_empty() {
        return None;
    }
    // Oversized bodies become window excerpts; the whole-body fallback would
    // only crowd out the rest of the expansion budget or degrade entirely.
    // Excerpted bodies carry the marker so renderers stay honest about the cut.
    let (code, excerpt) =
        match window_excerpt(&code, shaping.max_unit_tokens, &shaping.token_estimator) {
            Some(excerpt) => (excerpt, true),
            None => (code, false),
        };
    Some(
        ExpandedUnit::new(
            code,
            file_path,
            start_row + 1,
            end_row + 1,
            parts.name.clone(),
        )
        .with_expansion(parts.origin, parts.edge_label)
        .with_entity_id(parts.entity_id)
        .with_relation_type(relation.relation_type)
        .with_external(relation.is_external)
        .with_stdlib(relation.is_stdlib())
        .with_score(score)
        .with_excerpt(excerpt),
    )
}
