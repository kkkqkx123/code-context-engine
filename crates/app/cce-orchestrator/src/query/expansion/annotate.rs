//! Expansion annotation pipeline.

use super::resolver::*;
use super::shaping::*;
use std::path::Path;

use super::super::annotation::{
    AnnotatedResult, AnnotationMetadata, RelationAnnotationConfig, RelationAnnotator,
    SearchResultInput,
};
use super::super::relation_searcher::RelationSearcher;
use cce_codegraph::index::snapshot_query::SnapshotSymbolQueryOps;

pub use super::super::expansion_scoring::ExpansionScoring;

pub async fn annotate_hits_with_expansion(
    searcher: &RelationSearcher,
    project_root: &Path,
    items: &mut [super::super::types::SearchResult],
    config: &RelationAnnotationConfig,
    query: &str,
) {
    let resolver = NeighbourResolver::new(
        std::sync::Arc::new(RelationSearcher::clone(searcher)),
        project_root.to_path_buf(),
    )
    .with_query(query)
    .with_scoring(ExpansionScoring::from(config))
    .with_shaping(ExpansionShaping::from(config));
    annotate_hits_with_resolver(&resolver, items, config).await;
}

/// Resolver-injected variant of [`annotate_hits_with_expansion`].
///
/// This is the entry the engine's annotation step calls when a
/// [`NeighbourResolver`] is attached to the query options: identical
/// semantics, but the searcher and project root come from the injected
/// resolver instead of being re-resolved by the handler layer.
pub async fn annotate_hits_with_resolver(
    resolver: &NeighbourResolver,
    items: &mut [super::super::types::SearchResult],
    config: &RelationAnnotationConfig,
) {
    let mut config = config.clone();
    config.enable_annotation = true;
    config.expansion_enabled = true;
    config.workspace_root = Some(resolver.project_root.clone());
    if !resolver.domains.is_empty() {
        config.expansion_domains = resolver.domains.clone();
    }
    let forward_budget = config.forward_max_expanded_units.clamp(0, 8);
    let backward_budget = if config.expansion_include_callers {
        config.backward_max_expanded_units.clamp(0, 8)
    } else {
        0
    };
    if forward_budget == 0 && backward_budget == 0 {
        return;
    }
    let annotator = RelationAnnotator::new(config.clone());
    let mut batch = Vec::new();
    let mut positions = Vec::new();
    for (index, item) in items.iter().enumerate() {
        if item.content_state.is_reference()
            || item.content.trim().is_empty()
            || item.start_line == 0
            || item.end_line == 0
            || item.start_line > item.end_line
        {
            continue;
        }
        let (forward, backward) = resolver.resolve(ResolveHit {
            file_path: item.file_path.clone(),
            start_line: item.start_line,
            end_line: item.end_line,
            forward_budget,
            backward_budget,
            include_callers: config.expansion_include_callers,
            primary_score: item.score,
        });
        if forward.is_empty() && backward.is_empty() {
            continue;
        }
        batch.push((
            SearchResultInput {
                id: item.id.clone(),
                entity_id: item.entity_ids.first().copied(),
                name: item.name.clone(),
                kind: item.kind.clone(),
                file_path: item.file_path.clone(),
                start_line: item.start_line,
                end_line: item.end_line,
                content: item.content.clone(),
                score: item.score,
            },
            forward,
            backward,
        ));
        positions.push(index);
    }
    if batch.is_empty() {
        return;
    }
    match annotator.annotate_batch(batch).await {
        Ok(annotated) => apply_annotated(items, &positions, &annotated),
        Err(error) => {
            tracing::warn!(
                %error,
                "Batch expansion annotation failed; keeping unannotated bodies"
            );
        }
    }
}

/// Copy batch annotation results back onto their source hits.
///
/// The batch preserves input order, so results map back onto `positions`
/// one to one. Tail hits past the annotation budget come back unexpanded
/// and are left untouched.
pub(crate) fn apply_annotated(
    items: &mut [super::super::types::SearchResult],
    positions: &[usize],
    annotated: &[AnnotatedResult],
) {
    for (position, result) in positions.iter().zip(annotated.iter()) {
        if !result.metadata.expanded {
            continue;
        }
        let Some(item) = items.get_mut(*position) else {
            continue;
        };
        item.content = result.annotated_content.clone();
        record_expansion_metadata(item, &result.metadata);
    }
}

/// Record surviving expansion counts on a hit for API converters.
pub(crate) fn record_expansion_metadata(
    item: &mut super::super::types::SearchResult,
    metadata: &AnnotationMetadata,
) {
    item.metadata
        .insert("expanded".to_string(), metadata.expanded.to_string());
    item.metadata.insert(
        "expanded_nodes".to_string(),
        metadata.expanded_nodes.to_string(),
    );
    item.metadata.insert(
        "forward_nodes".to_string(),
        metadata.forward_nodes.to_string(),
    );
    item.metadata.insert(
        "backward_nodes".to_string(),
        metadata.backward_nodes.to_string(),
    );
    item.metadata.insert(
        "omitted_self_evident".to_string(),
        metadata.omitted_self_evident.to_string(),
    );
}

/// Human-readable stable ID for an entity, for joinable responses.
///
/// Falls back to the epoch-local `entity:{id}` form when the snapshot carries
/// no symbol key for the ID.
pub fn stable_id_of(searcher: &RelationSearcher, entity_id: cce_types::EntityId) -> String {
    searcher
        .query()
        .index()
        .get_symbol_key_by_entity_id(entity_id)
        .map(|key| key.stable_id().0)
        .unwrap_or_else(|| format!("entity:{}", entity_id.0))
}
