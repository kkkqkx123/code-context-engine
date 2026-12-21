//! Cross-group merging of undersized chunks.
//!
//! After per-group chunking, chunks below the min threshold are merged with
//! adjacent chunks (source-position order, adjacent groups only). The merged
//! chunk keeps the left chunk's identity and records every contributing group
//! in `ChunkMetadata::merged_group_ids`, so merged groups survive in relation
//! graphs and source attribution.

mod merge_strategy;

use std::collections::HashMap;

use cce_types::Span;
use cce_types::entity::EntityId;

use super::boundary::{SplitReason, cost};
#[cfg(test)]
use super::config::ChunkingConfig;
use super::result::{
    ChunkMetadata, ChunkPath, ChunkedResult, CodeSpecificMetadata, SourceSpanKind,
};

/// Remove duplicates while preserving the first-occurrence order.
///
/// `Vec::dedup` only removes consecutive duplicates; lists built by
/// concatenating several already-sorted entity id sequences (header +
/// member ids + source ids) can carry the same id in non-adjacent
/// positions, so a membership-set dedup is required.
fn dedup_preserving_order<T>(items: &mut Vec<T>)
where
    T: Eq + std::hash::Hash + Clone,
{
    let mut seen = std::collections::HashSet::new();
    items.retain(|item| seen.insert(item.clone()));
}

/// Merge the source coverage of two adjacent chunks.
///
/// The merged text is `a.text + b.text`, so the merged coverage is the union
/// of both chunks' source ranges — merged by adjacency/overlap — with an
/// enclosing span derived from the outermost endpoints. This is always
/// correct regardless of whether the chunks carry resolvable entity ids.
fn merge_source_coverage(
    a: &ChunkMetadata,
    b: &ChunkMetadata,
) -> (Span, Vec<Span>, SourceSpanKind) {
    let mut ranges: Vec<Span> = a.source_ranges.to_vec();
    ranges.extend_from_slice(&b.source_ranges);
    ranges.sort_by_key(|span| (span.start_byte, span.end_byte));

    let mut merged: Vec<Span> = Vec::with_capacity(ranges.len());
    for span in ranges {
        if let Some(last) = merged.last_mut()
            && span.start_byte <= last.end_byte.saturating_add(1)
        {
            if span.end_byte > last.end_byte {
                last.end_byte = span.end_byte;
                last.end_position = span.end_position;
            }
            continue;
        }
        merged.push(span);
    }

    if merged.is_empty() {
        return (Span::default(), vec![], SourceSpanKind::GroupFallback);
    }

    let first = merged[0];
    let source_span = merged.iter().skip(1).fold(first, |combined, current| {
        let start = if current.start_byte < combined.start_byte {
            current
        } else {
            &combined
        };
        let end = if current.end_byte > combined.end_byte {
            current
        } else {
            &combined
        };
        Span::new(
            start.start_byte,
            end.end_byte,
            start.start_position.row,
            start.start_position.column,
            end.end_position.row,
            end.end_position.column,
        )
    });

    let kind = merged_kind(a.source_span_kind, b.source_span_kind);

    (source_span, merged, kind)
}

/// Coverage kind of a chunk whose ranges are the union of two chunks' ranges.
///
/// The union covers the merged text exactly as well as the weaker of the two
/// inputs covered its own text: a merged range is exact only when both inputs
/// were exact, and stays reliable (enclosing) as long as neither input lost
/// its ownership. `GroupFallback`/`Unavailable` still absorb everything, since
/// the merged chunk inherits an input whose ownership could not be recovered.
fn merged_kind(a: SourceSpanKind, b: SourceSpanKind) -> SourceSpanKind {
    use SourceSpanKind::*;
    match (a, b) {
        (GroupFallback | Unavailable, _) | (_, GroupFallback | Unavailable) => GroupFallback,
        (EnclosingEntity, _) | (_, EnclosingEntity) => EnclosingEntity,
        (DocumentRange, ExactEntities) | (ExactEntities, DocumentRange) => EnclosingEntity,
        (DocumentRange, DocumentRange) => DocumentRange,
        (ExactEntities, ExactEntities) => ExactEntities,
    }
}

/// Merge two adjacent chunks into one.
///
/// The merged chunk keeps `a`'s identity (chunk_id, source_group_id, entity
/// kind) and records every group that contributed content in
/// `metadata.merged_group_ids`, so merged groups survive in relation graphs
/// and source attribution.
pub(crate) fn merge_two_chunks(
    a: &ChunkedResult,
    b: &ChunkedResult,
    combined_cost: usize,
    estimator: &cce_utils::token_estimation::TokenEstimator,
) -> ChunkedResult {
    let raw_merged = format!("{}\n\n{}", a.text, b.text);
    let merged_text = if a.path == ChunkPath::Embedding {
        super::boundary::ensure_single_trailing_file_role(&raw_merged, &a.metadata.file_path)
    } else {
        raw_merged
    };
    let token_count = if a.path == ChunkPath::Embedding {
        estimator.estimate_text(&merged_text)
    } else {
        combined_cost
    };

    let mut content_entity_ids = a.metadata.content_entity_ids().to_vec();
    content_entity_ids.extend_from_slice(b.metadata.content_entity_ids());
    dedup_preserving_order(&mut content_entity_ids);

    // Merge display names positionally aligned with the deduplicated ID list.
    // Chunks with missing/legacy name lists contribute empty entries, which
    // downstream consumers treat as "name unknown".
    fn aligned_names(chunk: &ChunkedResult) -> Vec<(EntityId, String)> {
        let code = chunk.metadata.as_code();
        let ids = chunk.metadata.content_entity_ids();
        let names = code
            .map(|m| m.content_entity_names.as_slice())
            .unwrap_or(&[]);
        ids.iter()
            .enumerate()
            .map(|(i, id)| (*id, names.get(i).cloned().unwrap_or_default()))
            .collect()
    }
    let mut name_by_id: Vec<(EntityId, String)> = aligned_names(a);
    name_by_id.extend(aligned_names(b));
    name_by_id.dedup_by(|a, b| a.0 == b.0);
    let content_entity_names: Vec<String> = content_entity_ids
        .iter()
        .map(|id| {
            name_by_id
                .iter()
                .find(|(nid, _)| nid == id)
                .map(|(_, name)| name.clone())
                .unwrap_or_default()
        })
        .collect();

    // Merge display kinds with the same positional convention as names.
    fn aligned_kinds(chunk: &ChunkedResult) -> Vec<(EntityId, String)> {
        let code = chunk.metadata.as_code();
        let ids = chunk.metadata.content_entity_ids();
        let kinds = code
            .map(|m| m.content_entity_kinds.as_slice())
            .unwrap_or(&[]);
        ids.iter()
            .enumerate()
            .map(|(i, id)| (*id, kinds.get(i).cloned().unwrap_or_default()))
            .collect()
    }
    let mut kind_by_id: Vec<(EntityId, String)> = aligned_kinds(a);
    kind_by_id.extend(aligned_kinds(b));
    kind_by_id.dedup_by(|a, b| a.0 == b.0);
    let content_entity_kinds: Vec<String> = content_entity_ids
        .iter()
        .map(|id| {
            kind_by_id
                .iter()
                .find(|(nid, _)| nid == id)
                .map(|(_, kind)| kind.clone())
                .unwrap_or_default()
        })
        .collect();

    let mut context_entity_ids = a.metadata.context_entity_ids().to_vec();
    context_entity_ids.extend_from_slice(b.metadata.context_entity_ids());
    dedup_preserving_order(&mut context_entity_ids);

    let mut modifiers = a
        .metadata
        .as_code()
        .map(|m| m.modifiers.clone())
        .unwrap_or_default();
    if let Some(b_code) = b.metadata.as_code() {
        modifiers.extend_from_slice(&b_code.modifiers);
    }
    dedup_preserving_order(&mut modifiers);

    let mut related_groups = a.related_groups.clone();
    for rel in &b.related_groups {
        let is_dup = related_groups
            .iter()
            .any(|r| r.group_id == rel.group_id && r.relation_type == rel.relation_type);
        if !is_dup {
            related_groups.push(rel.clone());
        }
    }

    let mut merged_group_ids = a.metadata.merged_group_ids.clone();
    if !merged_group_ids.contains(&b.source_group_id) {
        merged_group_ids.push(b.source_group_id.clone());
    }
    for gid in &b.metadata.merged_group_ids {
        if !merged_group_ids.contains(gid) {
            merged_group_ids.push(gid.clone());
        }
    }

    let (source_span, source_ranges, source_span_kind) =
        merge_source_coverage(&a.metadata, &b.metadata);

    // Merges only run between same-side chunks (`should_merge` enforces the
    // `TestInfo::can_merge` boundary), so the merge preserves that side.
    // `merge` keeps `Test` over `Unknown` and `Ast` over `Path` for the
    // residual granularity difference within one side.
    let test_info = a.metadata.test_info.merge(&b.metadata.test_info);

    let mut bm25_keywords = a.bm25_keywords.clone();
    bm25_keywords.extend_from_slice(&b.bm25_keywords);
    // Chunks merged from the same group repeat the owner and member names
    // on both sides; consecutive-only dedup leaves non-adjacent repeats
    // behind and inflates term frequency for the merged chunk. Drop every
    // repeat while keeping first-seen order.
    let mut seen_keywords = std::collections::HashSet::new();
    bm25_keywords.retain(|keyword| seen_keywords.insert(keyword.clone()));

    // A merged chunk covers both inputs, so its title must name both.
    // Keeping only the left title misattributes the right content
    // (e.g. a Render body titled as Cookie), which kills qualified
    // queries against the absorbed entity. Combine distinct titles;
    // shared owner prefixes collapse (`Context.Cookie` + `Context.Render`
    // becomes `Context.Cookie + Render`) to stay within title budgets.
    let merged_title = match (&a.bm25_title, &b.bm25_title) {
        (Some(a_title), Some(b_title)) if a_title != b_title => {
            let (a_owner, a_name) = a_title.rsplit_once('.').unwrap_or(("", a_title.as_str()));
            let (b_owner, b_name) = b_title.rsplit_once('.').unwrap_or(("", b_title.as_str()));
            if !a_owner.is_empty() && a_owner == b_owner {
                Some(format!("{a_owner}.{a_name} + {b_name}"))
            } else {
                Some(format!("{a_title} + {b_title}"))
            }
        }
        (Some(_), _) => a.bm25_title.clone(),
        (None, Some(_)) => b.bm25_title.clone(),
        (None, None) => None,
    };

    let bm25_word_count = cost(&merged_text, ChunkPath::Bm25);

    let code_metadata = CodeSpecificMetadata {
        content_entity_ids,
        content_entity_names,
        content_entity_kinds,
        context_entity_ids,
        entity_kind: a.metadata.entity_kind().unwrap_or_default(),
        modifiers,
        split_reason: SplitReason::MemberBoundary,
        is_fragment: false,
        fragment_index: None,
        total_fragments: None,
        original_entity_id: a.metadata.as_code().and_then(|m| m.original_entity_id),
        pattern_info: a.metadata.as_code().and_then(|m| m.pattern_info.clone()),
    };

    ChunkedResult {
        chunk_id: a.chunk_id.clone(),
        source_group_id: a.source_group_id.clone(),
        path: a.path,
        group_type: a.group_type,
        chunk_index: a.chunk_index,
        total_chunks: a.total_chunks,
        text: merged_text,
        bm25_title: merged_title,
        bm25_keywords,
        token_count,
        start_byte: a.start_byte,
        end_byte: b.end_byte,
        related_groups,
        // Topic purity is conjunctive: the merged chunk stays self-contained
        // only when both sides were. A pure-topic chunk that absorbs a plain
        // residue becomes mixed content and must not keep vetoing further
        // rescue merges down the chain.
        self_contained: a.self_contained && b.self_contained,
        truncated: a.truncated || b.truncated,
        metadata: ChunkMetadata {
            content_type: a.metadata.content_type.clone(),
            file_path: a.metadata.file_path.clone(),
            source_span,
            source_ranges,
            source_span_kind,
            bm25_word_count: Some(bm25_word_count),
            segment_id: a.metadata.segment_id.clone(),
            merged_group_ids,
            test_info,
            file_category: a.metadata.file_category,
            code_metadata: Some(code_metadata),
            doc_metadata: a.metadata.doc_metadata.clone(),
        },
    }
}

/// Merge small chunks cross-group.
///
/// Sorts chunks by source position (using group span), then merges adjacent chunks
/// where either side is below the min threshold and the combined size fits
/// within the merge ceiling. The decision is delegated to
/// `merge_strategy::should_merge`, which applies the shared min/ceiling
/// limits from `boundary::merge_limits` plus the Embedding-only
/// self-contained exemption (which yields once every self-contained side is
/// at or above min), identical to the intra-splitter pass in
/// `splitter::TextSplitter`.
///
/// Cost is path-dependent: the Embedding path measures estimated tokens
/// (re-estimated on the combined text), the BM25 path measures actual word
/// counts (exact sum, since the separator adds no words). The BM25 merge
/// ceiling is hard-capped at `max_bm25_terms`: `cross_group_merge_threshold`
/// (an embedding-token setting) must never widen the BM25 limit.
///
/// Uses a stack-based approach to enable chain merging: after merging two chunks,
/// the resulting chunk is checked against the next chunk for further merging.
#[cfg(test)]
pub(crate) fn merge_small_chunks_cross_group(
    chunks: Vec<ChunkedResult>,
    group_spans: &HashMap<String, Span>,
    config: &ChunkingConfig,
) -> Vec<ChunkedResult> {
    let path = chunks
        .first()
        .map(|chunk| chunk.path)
        .unwrap_or(ChunkPath::Embedding);
    let budget = config.budget(path, false, 0);
    merge_small_chunks_cross_group_with_budget(chunks, group_spans, &budget)
}

/// Cross-group merge against the budget derived by the caller from the
/// original configuration. Passing the budget directly keeps the
/// content hard limit, measured reserve, and estimator priced exactly
/// once, instead of re-deriving them from a config whose limits were
/// already rewritten to derived values.
pub(crate) fn merge_small_chunks_cross_group_with_budget(
    mut chunks: Vec<ChunkedResult>,
    group_spans: &HashMap<String, Span>,
    budget: &cce_config::modules::ChunkBudget,
) -> Vec<ChunkedResult> {
    if chunks.len() <= 1 {
        return chunks;
    }

    let path = chunks[0].path;

    merge_strategy::sort_chunks_by_span(&mut chunks, group_spans);

    let mut stack: Vec<ChunkedResult> = Vec::with_capacity(chunks.len());
    // Chunks this pass actually folded into a neighbour. Only they lose their
    // intra-group fragment bookkeeping: a chunk that merely passed through the
    // stack is still one piece of its own group's split.
    let mut merged_ids: std::collections::HashSet<String> = std::collections::HashSet::new();

    for chunk in chunks {
        stack.push(chunk);

        while stack.len() >= 2 {
            let len = stack.len();
            let top = &stack[len - 1];
            let prev = &stack[len - 2];

            if merge_strategy::should_merge_with_budget(prev, top, path, budget) {
                let combined =
                    merge_strategy::combined_cost(prev, top, path, &budget.token_estimator);
                let merged = merge_two_chunks(prev, top, combined, &budget.token_estimator);
                merged_ids.insert(merged.chunk_id.clone());
                stack.pop();
                stack.pop();
                stack.push(merged);
            } else {
                break;
            }
        }
    }

    let total = stack.len();
    for (idx, chunk) in stack.iter_mut().enumerate() {
        chunk.chunk_index = idx;
        chunk.total_chunks = total;
        if merged_ids.contains(&chunk.chunk_id)
            && let Some(code) = chunk.metadata.as_code_mut()
        {
            code.is_fragment = false;
            code.fragment_index = None;
            code.total_fragments = None;
        }
    }

    stack
}

#[cfg(test)]
mod tests;
