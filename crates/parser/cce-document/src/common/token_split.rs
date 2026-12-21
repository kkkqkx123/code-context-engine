use std::ops::Range;

use cce_config::modules::ChunkingConfig;
use cce_types::ChunkPath;
use cce_utils::text::floor_char_boundary;

#[derive(Debug, Clone)]
pub struct ChunkBoundary {
    pub start_byte: usize,
    pub end_byte: usize,
}

impl ChunkBoundary {
    pub fn new(start_byte: usize, end_byte: usize) -> Self {
        Self {
            start_byte,
            end_byte,
        }
    }
}

pub fn split_by_tokens(text: &str, path: ChunkPath, config: &ChunkingConfig) -> Vec<ChunkBoundary> {
    split_by_tokens_in_range(text, 0..text.len(), path, config)
}

pub fn split_by_tokens_in_range(
    text: &str,
    range: Range<usize>,
    path: ChunkPath,
    config: &ChunkingConfig,
) -> Vec<ChunkBoundary> {
    let mut boundaries = Vec::new();
    let mut current_pos = range.start;
    // Split against the content hard limit (template overhead and the
    // heuristic safety margin already carved out), matching the limit
    // the pipeline enforces afterwards.
    let limit = config.content_hard_limit(path);
    if limit == 0 {
        if current_pos < range.end {
            boundaries.push(ChunkBoundary::new(current_pos, range.end));
        }
        return boundaries;
    }

    while current_pos < range.end {
        let remaining = &text[current_pos..range.end];
        // Window exact pricing to a bounded prefix (see the AST-to-NL
        // twin of this splitter): mega-sized texts encode O(window)
        // per segment instead of the whole remaining suffix.
        let window_len = if config.unit(path) == cce_text::ChunkUnit::Tokens {
            let bound = limit
                .saturating_mul(16)
                .saturating_add(4096)
                .min(remaining.len());
            floor_char_boundary(remaining, bound)
        } else {
            remaining.len()
        };
        let prefix = cce_text::truncate_to_cost_with(
            &remaining[..window_len],
            config.unit(path),
            limit,
            config.token_estimator(),
        );
        let mut safe_end = current_pos + prefix.len();
        if safe_end <= current_pos {
            safe_end = remaining
                .chars()
                .next()
                .map(|character| current_pos + character.len_utf8())
                .unwrap_or(range.end);
        }
        let target = find_good_split_point(text, current_pos, safe_end);
        let target = target.clamp(current_pos, safe_end);
        if target > current_pos && target <= safe_end {
            safe_end = target;
        }
        boundaries.push(ChunkBoundary::new(current_pos, safe_end));
        current_pos = safe_end;
    }

    boundaries
}

fn find_good_split_point(text: &str, start: usize, target: usize) -> usize {
    let start = floor_char_boundary(text, start.min(text.len()));
    if !text.is_char_boundary(start) {
        return target.clamp(start, text.len());
    }

    let target = floor_char_boundary(text, target.clamp(start, text.len()));
    if target >= text.len() {
        return text.len();
    }

    let search_window = target.saturating_sub(start).max(50);
    let window_start = floor_char_boundary(text, target.saturating_sub(search_window).max(start));

    if let Some(fence_pos) = find_preceding_line_start(text, window_start, target, "```") {
        return fence_pos.clamp(start, target);
    }

    let preferred_start = window_start;
    let mut sentence_boundary = None;
    let mut whitespace_boundary = None;
    let mut newline_boundary = None;
    for (relative, ch) in text[start..target].char_indices() {
        let end = start + relative + ch.len_utf8();
        if ch.is_whitespace() {
            whitespace_boundary = Some(end);
        }
        if ch == '\n' && end >= preferred_start {
            newline_boundary = Some(end);
        }
        if end >= preferred_start && matches!(ch, '.' | '!' | '?' | '。' | '！' | '？') {
            sentence_boundary = Some(end);
        }
    }

    let candidate = sentence_boundary
        .or(newline_boundary)
        .or(whitespace_boundary)
        .unwrap_or(target);

    avoid_incomplete_expression(text, start, candidate)
}

fn find_preceding_line_start(text: &str, start: usize, end: usize, marker: &str) -> Option<usize> {
    let search_region = &text[start..end];
    let rel = search_region.rfind(marker)?;
    let abs = start + rel;
    let line_start = text[start..abs]
        .rfind('\n')
        .map(|rel_nl| start + rel_nl + 1)
        .unwrap_or(start);
    Some(floor_char_boundary(text, line_start))
}

fn avoid_incomplete_expression(text: &str, chunk_start: usize, split: usize) -> usize {
    if split <= chunk_start || split >= text.len() {
        return split;
    }

    let prefix = &text[chunk_start..split];
    let last_non_ws = prefix.trim_end().chars().next_back();

    let is_incomplete = match last_non_ws {
        Some('=' | '{' | '(' | '[' | ',' | '.' | ':') => true,
        Some('-') | Some('>') => {
            prefix.trim_end().ends_with("->") || prefix.trim_end().ends_with("=>")
        }
        _ => false,
    };

    if is_incomplete {
        if let Some(rel) = prefix.rfind("\n\n") {
            let candidate = chunk_start + rel + 2;
            if candidate > chunk_start {
                return candidate;
            }
        }
        if let Some(rel) = prefix.rfind('\n') {
            let candidate = chunk_start + rel + 1;
            if candidate > chunk_start {
                return candidate;
            }
        }
    }

    split
}
