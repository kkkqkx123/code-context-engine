//! Entity mapping utilities
//!
//! Provides chunk-to-entity mapping and chunk record lookups,
//! eliminating SQLite query code duplication.

use std::collections::HashMap;
use std::path::PathBuf;

use crate::index::vector_store::MetadataStore;
use crate::query::error::Result;
use crate::query::filter::QueryFilter;
use crate::query::types::SearchResult;
use crate::query::types::content_reference::{
    ContentState, DowngradeReason, file_level_reference, reference_content,
};
use cce_storage_common::metadb::ChunkRecord;
use cce_storage_common::source::{SourceFileCache, read_source_lines_cached};
use cce_utils::token_estimation::TokenEstimator;

/// Fetch chunk records by chunk IDs through the backend-neutral
/// [`MetadataStorage`] contract, resolving the full epoch view.
///
/// Same two-stage resolution as [`get_chunk_records`] ("own first,
/// miss → parent", dropping parent hits of overridden files); the epoch
/// filtering runs inside the branch implementation while the
/// excluded-file decision stays with the caller view.
pub async fn get_chunk_records_from_store(
    store: &MetadataStore,
    chunk_ids: &[String],
    project_id: i64,
    query_filter: &QueryFilter,
) -> Result<Option<HashMap<String, ChunkRecord>>> {
    if chunk_ids.is_empty() {
        return Ok(Some(HashMap::new()));
    }

    let view = match cce_tools::EpochView::inherited(
        query_filter.epoch_value(),
        query_filter.parent_epoch(),
        query_filter.excluded_files().to_vec(),
    ) {
        Ok(view) => view,
        Err(e) => {
            tracing::warn!("Invalid epoch view for chunk lookup: {e}");
            return Ok(None);
        }
    };
    Ok(cce_tools::store::get_chunk_records(store, chunk_ids, project_id, &view).await)
}

/// Downgrade empty bodies to honest references when no store is available.
///
/// Enrichment without a relation store cannot materialize content; hits with
/// an empty body become file-level or range references instead of keeping a
/// full state with no content.
pub fn downgrade_empty_bodies(results: &mut Vec<SearchResult>) {
    let empty: HashMap<String, ChunkRecord> = HashMap::new();
    enrich_results(
        results,
        &empty,
        None,
        usize::MAX,
        &TokenEstimator::default(),
    );
}

/// Resolve a project root directory through the relation store.
///
/// Query contexts only know `project_id`; chunk file paths are stored relative
/// to the project root, so the root is recovered from the project registry.
/// Returns `None` when the project row or its root path is unavailable.
pub async fn resolve_project_root_from_store(
    store: &MetadataStore,
    project_id: i64,
) -> Option<PathBuf> {
    cce_tools::store::resolve_project_root(store, project_id).await
}

/// Batch-enrich results sharing one file-content cache.
///
/// Materialization is mandatory: every result either carries its full body
/// (within the token budget) or a file-and-range reference. Metadata (file
/// path, line range, kind) is taken from the chunk record; an unreadable file
/// becomes a reference rather than an empty body.
///
/// After enrichment, results that downgraded to file references for the same
/// file are deduplicated by file_path, keeping the highest-scoring one.
pub fn enrich_results(
    results: &mut Vec<SearchResult>,
    chunk_records: &HashMap<String, ChunkRecord>,
    project_root: Option<&std::path::Path>,
    max_content_tokens: usize,
    estimator: &TokenEstimator,
) {
    let mut cache = SourceFileCache::new();
    for result in results.iter_mut() {
        materialize(
            result,
            chunk_records,
            project_root,
            &mut cache,
            max_content_tokens,
            estimator,
        );
    }
    dedup_file_references(results);
}

/// Deduplicate file-reference results by file path plus line interval.
///
/// Non-overlapping intervals from the same file are kept as separate
/// references; overlapping intervals keep the highest score. Full bodies
/// never participate here.
fn dedup_file_references(results: &mut Vec<SearchResult>) {
    let mut keep = vec![true; results.len()];
    for i in 0..results.len() {
        if !keep[i] || !results[i].content_state.is_reference() {
            continue;
        }
        for j in (i + 1)..results.len() {
            if !keep[j] || !results[j].content_state.is_reference() {
                continue;
            }
            if results[i].file_path != results[j].file_path {
                continue;
            }
            if intervals_overlap(
                results[i].start_line,
                results[i].end_line,
                results[j].start_line,
                results[j].end_line,
            ) {
                if results[j].score > results[i].score {
                    keep[i] = false;
                    break;
                } else {
                    keep[j] = false;
                }
            }
        }
    }
    let mut write_idx = 0;
    for (read_idx, &keep_item) in keep.iter().enumerate() {
        if keep_item {
            results.swap(write_idx, read_idx);
            write_idx += 1;
        }
    }
    results.truncate(write_idx);
}

/// Whether two closed line intervals overlap or touch at an endpoint.
fn intervals_overlap(a_start: u32, a_end: u32, b_start: u32, b_end: u32) -> bool {
    let (a_start, a_end) = (a_start.min(a_end), a_start.max(a_end));
    let (b_start, b_end) = (b_start.min(b_end), b_start.max(b_end));
    a_start <= b_end + 1 && b_start <= a_end + 1
}

fn materialize(
    result: &mut SearchResult,
    chunk_records: &HashMap<String, ChunkRecord>,
    project_root: Option<&std::path::Path>,
    cache: &mut SourceFileCache,
    max_content_tokens: usize,
    estimator: &TokenEstimator,
) {
    let Some(chunk) = chunk_records.get(&result.id) else {
        if result.content.is_empty() {
            // A chunk hit without a record means the index and query metadata
            // stores diverged. Downgrade honestly instead of keeping the
            // recall-stage Full state with an empty body.
            result.content_state = ContentState::Reference(DowngradeReason::ChunkMissing);
            if result.start_line == 0 && result.end_line == 0 {
                result.content =
                    file_level_reference(&result.file_path, DowngradeReason::ChunkMissing);
            } else {
                result.content = reference_content(
                    &result.file_path,
                    result.start_line,
                    result.end_line,
                    0,
                    DowngradeReason::ChunkMissing,
                );
            }
            result.metadata.insert(
                "downgrade".to_string(),
                DowngradeReason::ChunkMissing.note().to_string(),
            );
        }
        return;
    };

    // Metadata is authoritative from the chunk record. Chunk records store
    // tree-sitter's zero-based rows; this type exposes one-based line numbers,
    // so the boundary conversion happens here and nowhere downstream.
    //
    // A retrieved chunk is only a fragment of its group. Materialize the
    // whole group span so callers receive the complete method/entity and the
    // dedup-by-alignment-key step above collapses sibling fragments onto one
    // result instead of returning partial bodies.
    let (group_start, group_end) = chunk_records
        .values()
        .filter(|candidate| {
            candidate.file_path == chunk.file_path && candidate.segment_id == chunk.segment_id
        })
        .fold((chunk.start_line, chunk.end_line), |acc, candidate| {
            (
                acc.0.min(candidate.start_line),
                acc.1.max(candidate.end_line),
            )
        });
    result.file_path = chunk.file_path.clone();
    result.start_line = to_one_based_line(group_start);
    result.end_line = to_one_based_line(group_end);
    // The chunk-level type describes the group container; refine to the hit's
    // own entity kind the same way the display name is refined below.
    result.kind = choose_entity_kind(chunk, &result.entity_ids, &chunk.chunk_type);
    result.truncated = chunk.truncated != 0;

    let entity_names: Vec<String> = serde_json::from_str(&chunk.entity_names).unwrap_or_default();
    if !entity_names.is_empty() {
        // After hybrid expansion a result carries at most one entity; name
        // it with that entity's own display name when available. Otherwise
        // fall back to the group title (the owning type for container
        // groups), and only then to the first named entry.
        result.name = choose_entity_name(
            &chunk.entity_ids,
            &entity_names,
            &chunk.group_title,
            &result.entity_ids,
        );
    }

    let sqlite_entity_ids: Vec<i64> = serde_json::from_str(&chunk.entity_ids).unwrap_or_default();
    if result.entity_ids.is_empty() && !sqlite_entity_ids.is_empty() {
        // Fallback: populate entity_ids from SQLite if the payload/BM25
        // index didn't carry them.
        result.entity_ids = sqlite_entity_ids
            .iter()
            .map(|&id| cce_types::EntityId(id as u64))
            .collect();
    }

    // Body materialization: read the live source, then apply the budget. The
    // reader indexes by zero-based row, so it keeps the raw chunk values while
    // `result` carries the one-based translation for presentation.
    //
    // A group span over budget narrows to the hit chunk's own span instead
    // of degrading straight to a bare reference: the chunk is what matched
    // the query, so its body is the most relevant answer available. Only a
    // chunk that is itself over budget still becomes a reference.
    let group_body = read_source_lines_cached(
        cache,
        project_root,
        &chunk.file_path,
        group_start.max(0) as u32,
        group_end.max(0) as u32,
    );
    let Some(group_body) = group_body else {
        result.content_state = ContentState::Reference(DowngradeReason::FileMissing);
        result.content = reference_content(
            &chunk.file_path,
            result.start_line,
            result.end_line,
            0,
            DowngradeReason::FileMissing,
        );
        result.metadata.insert(
            "downgrade".to_string(),
            DowngradeReason::FileMissing.note().to_string(),
        );
        return;
    };
    let group_tokens = estimator.estimate_text(&group_body);
    if group_tokens <= max_content_tokens {
        result.content_state = ContentState::Full;
        result.content = group_body;
        return;
    }
    if chunk.start_line != group_start || chunk.end_line != group_end {
        let chunk_body = read_source_lines_cached(
            cache,
            project_root,
            &chunk.file_path,
            chunk.start_line.max(0) as u32,
            chunk.end_line.max(0) as u32,
        );
        if let Some(chunk_body) = chunk_body
            && !chunk_body.trim().is_empty()
            && estimator.estimate_text(&chunk_body) <= max_content_tokens
        {
            result.start_line = to_one_based_line(chunk.start_line);
            result.end_line = to_one_based_line(chunk.end_line);
            result.content_state = ContentState::Full;
            result.content = chunk_body;
            result.metadata.insert(
                "group_narrowed".to_string(),
                format!(
                    "group {}-{} (~{} tokens) over budget; showing hit chunk",
                    to_one_based_line(group_start),
                    to_one_based_line(group_end),
                    group_tokens,
                ),
            );
            return;
        }
    }
    result.content_state = ContentState::Reference(DowngradeReason::OverLimit);
    result.content = reference_content(
        &chunk.file_path,
        result.start_line,
        result.end_line,
        group_tokens,
        DowngradeReason::OverLimit,
    );
    result.metadata.insert(
        "downgrade".to_string(),
        DowngradeReason::OverLimit.note().to_string(),
    );
}

/// Translate a stored zero-based row index into a one-based line number.
///
/// Chunk records persist tree-sitter rows, whose zero encodes the first line.
/// Presentation layers — reference lines, search hits, judgment expectations —
/// all speak one-based line numbers, so the conversion is centralized here.
/// A negative stored value is treated as line one rather than clamped away,
/// keeping the result a valid one-based line for any input.
fn to_one_based_line(row: i64) -> u32 {
    if row < 0 { 1 } else { (row as u64 + 1) as u32 }
}

/// Pick the display kind for an enriched hit.
///
/// Mirrors the display-name refinement: when the hit represents exactly one
/// entity, the kind stored positionally alongside that entity wins; missing
/// entries fall back to the chunk-level type.
fn choose_entity_kind(
    chunk: &ChunkRecord,
    hit_entity_ids: &[cce_types::EntityId],
    chunk_type: &str,
) -> String {
    let stored_ids: Vec<i64> = serde_json::from_str(&chunk.entity_ids).unwrap_or_default();
    if let [only] = hit_entity_ids
        && let Some(index) = stored_ids.iter().position(|&id| id as u64 == only.0)
    {
        let kinds: Vec<String> = serde_json::from_str(&chunk.entity_kinds).unwrap_or_default();
        if let Some(kind) = kinds.get(index).filter(|kind| !kind.is_empty()) {
            return kind.clone();
        }
    }
    chunk_type.to_string()
}
/// Pick the display name for an enriched hit.
///
/// `stored_ids`/`names` are positionally aligned lists persisted with the
/// chunk. When the hit represents exactly one entity (the post-expansion
/// contract), the matching entry wins. Otherwise a bare group title wins when
/// present (it names the owning container, unlike the first member). A dotted
/// title is ownership qualification synthesized for BM25 retrieval (file stem
/// or parent owner), not a display name, so multi-entity hits prefer the
/// first bare per-entity name in that case and keep the title only as a last
/// resort. Entries are scanned in order only on legacy rows, and empty
/// strings (unknown names) are skipped.
fn choose_entity_name(
    stored_ids: &str,
    names: &[String],
    group_title: &str,
    hit_entity_ids: &[cce_types::EntityId],
) -> String {
    let stored_ids: Vec<i64> = serde_json::from_str(stored_ids).unwrap_or_default();
    if let [only] = hit_entity_ids
        && let Some(index) = stored_ids.iter().position(|&id| id as u64 == only.0)
        && let Some(name) = names.get(index).filter(|name| !name.is_empty())
    {
        return name.clone();
    }
    let first_bare = names
        .iter()
        .find(|name| !name.is_empty())
        .cloned()
        .unwrap_or_default();
    if group_title.is_empty() || (group_title.contains('.') && !first_bare.is_empty()) {
        return first_bare;
    }
    group_title.to_string()
}

#[cfg(test)]
mod tests;
