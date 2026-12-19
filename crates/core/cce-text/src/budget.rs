//! Budget units shared by every chunking path.
//!
//! A chunk limit is only meaningful together with the unit it is measured
//! in. The embedding path counts estimated tokens; the keyword path counts
//! the terms the index tokenizer will produce. Both the splitter and the
//! injection must use the same unit as the limit they are checked against,
//! otherwise a text can pass one check and fail the other.

use std::sync::LazyLock;

use cce_utils::token_estimation::TokenEstimator;

/// Coefficient estimator used by the no-config entry points. Paths that
/// own a resolved embedding model pass their estimator explicitly through
/// the `*_with` variants instead of reading process-wide state.
static DEFAULT_ESTIMATOR: LazyLock<TokenEstimator> = LazyLock::new(TokenEstimator::default);

use crate::segment::{segment_text, shared_jieba};

/// The unit a chunk limit is expressed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkUnit {
    /// Estimated tokens for the embedding provider.
    Tokens,
    /// Terms produced by the keyword index tokenizer.
    Terms,
}

impl ChunkUnit {
    /// The cost of `text` in this unit under the coefficient default.
    ///
    /// Retained for callers without a resolved embedding model; token
    /// paths that own an estimator use [`Self::cost_with`].
    pub fn cost(self, text: &str) -> usize {
        self.cost_with(text, &DEFAULT_ESTIMATOR)
    }

    /// The cost of `text` in this unit under `estimator`.
    ///
    /// The terms unit ignores the estimator: segments sharing one indexed
    /// position cost one no matter how many split forms the index keeps,
    /// and CJK dictionary segments each keep their own position.
    pub fn cost_with(self, text: &str, estimator: &TokenEstimator) -> usize {
        match self {
            Self::Tokens => estimator.estimate_text(text),
            Self::Terms => position_count(text),
        }
    }

    /// Whether `text` fits a limit expressed in this unit.
    ///
    /// A limit of zero disables the check.
    pub fn fits(self, text: &str, limit: usize) -> bool {
        self.fits_with(text, limit, &DEFAULT_ESTIMATOR)
    }

    /// Whether `text` fits under `estimator`; zero limit disables.
    pub fn fits_with(self, text: &str, limit: usize, estimator: &TokenEstimator) -> bool {
        limit == 0 || self.cost_with(text, estimator) <= limit
    }
}

/// The longest prefix of `text` whose cost does not exceed `limit`.
///
/// The returned slice is always aligned to a character boundary. An empty
/// prefix is returned when even the first character exceeds the limit; the
/// caller decides whether that is a configuration error.
/// Per-character token-estimate weights mirroring the estimator's
/// heuristic counting with its own coefficients (ASCII fast
/// path and mixed-text path have different control-character handling;
/// both are replicated here so prefix costs computed from the table
/// match whole-text estimates under the same estimator).
fn char_token_weight(ch: char, ascii_only: bool, estimator: &TokenEstimator) -> f32 {
    if ascii_only {
        if ch == ' ' || ch == '\t' || ch == '\n' {
            estimator.whitespace_factor
        } else if ch.is_ascii_punctuation() {
            estimator.symbol_factor
        } else {
            estimator.latin_factor
        }
    } else if ch == ' ' || ch == '\t' || ch == '\n' {
        estimator.whitespace_factor
    } else if ch.is_ascii() {
        if ch.is_ascii_whitespace() || ch.is_ascii_control() {
            0.0
        } else if ch.is_ascii_punctuation() {
            estimator.symbol_factor
        } else {
            estimator.latin_factor
        }
    } else if TokenEstimator::is_cjk(ch) {
        estimator.cjk_factor
    } else {
        estimator.other_unicode_factor
    }
}

/// Char-boundary byte offsets plus cumulative token weights per char:
/// `cum[k]` is the unrounded estimated cost of the first `k` chars.
///
/// The table follows the supplied estimator: with a resolved tokenizer
/// the cumulative cost counts tokens whose end offset falls at or before
/// each char end; otherwise the estimator's coefficients weight each
/// char.
fn token_cost_table(text: &str, estimator: &TokenEstimator) -> (Vec<usize>, Vec<f32>) {
    if let Some(ends) = estimator.token_ends(text)
        && !ends.is_empty()
    {
        return tokenizer_cost_table(text, &ends);
    }
    let ascii_only = text.is_ascii();
    let mut bounds = Vec::with_capacity(text.len() + 1);
    let mut cum = Vec::with_capacity(text.len() + 1);
    bounds.push(0);
    cum.push(0.0f32);
    let mut acc = 0.0f32;
    for (_, ch) in text.char_indices() {
        acc += char_token_weight(ch, ascii_only, estimator);
        cum.push(acc);
        bounds.push(bounds.last().copied().unwrap_or(0) + ch.len_utf8());
    }
    (bounds, cum)
}

/// Cumulative table from tokenizer end offsets: `cum[k]` counts the
/// tokens ending at or before the end of the `k`-th char. Token ends
/// inside a multi-byte char are attributed to that char's end, keeping
/// every boundary on a char boundary.
fn tokenizer_cost_table(text: &str, ends: &[usize]) -> (Vec<usize>, Vec<f32>) {
    let mut bounds = Vec::with_capacity(text.len() + 1);
    let mut cum = Vec::with_capacity(text.len() + 1);
    bounds.push(0);
    cum.push(0.0f32);
    let mut ended = 0usize;
    for (byte_idx, ch) in text.char_indices() {
        let char_end = byte_idx + ch.len_utf8();
        while ended < ends.len() && ends[ended] <= char_end {
            ended += 1;
        }
        bounds.push(char_end);
        cum.push(ended as f32);
    }
    (bounds, cum)
}

/// Byte ranges of tokens that own an indexed position, in order.
fn position_token_ranges(text: &str) -> Vec<(usize, usize)> {
    segment_text(text, shared_jieba())
        .into_iter()
        .filter(|token| token.position_length == 1)
        .map(|token| (token.offset_from, token.offset_to))
        .collect()
}

fn next_char_boundary(text: &str, byte: usize) -> usize {
    text[byte..]
        .chars()
        .next()
        .map_or(text.len(), |ch| byte + ch.len_utf8())
}

fn prev_char_boundary(text: &str, byte: usize) -> usize {
    text[..byte]
        .chars()
        .next_back()
        .map_or(0, |ch| byte - ch.len_utf8())
}

/// Extend `end` over the whitespace run starting at `end`.
///
/// Whitespace never adds an indexed position, so the whole run shares
/// the cost of the prefix before it and can be consumed in one step.
fn include_trailing_whitespace(text: &str, mut end: usize) -> usize {
    while end < text.len() {
        let ch = text[end..].chars().next().unwrap_or_default();
        if !ch.is_whitespace() {
            break;
        }
        end += ch.len_utf8();
    }
    end
}

/// Extend `start` backwards over the whitespace run ending at `start`.
fn include_leading_whitespace(text: &str, mut start: usize) -> usize {
    while start > 0 {
        let prev = prev_char_boundary(text, start);
        if !text[prev..start]
            .chars()
            .next()
            .is_some_and(|c| c.is_whitespace())
        {
            break;
        }
        start = prev;
    }
    start
}

/// The largest indexed-position end strictly before `end`, if any.
fn prev_position_end(positions: &[(usize, usize)], end: usize) -> Option<usize> {
    positions
        .iter()
        .rev()
        .find(|&&(_, e)| e < end)
        .map(|&(_, e)| e)
}

/// The smallest indexed-position end strictly after `end`, if any.
fn next_position_end(positions: &[(usize, usize)], end: usize) -> Option<usize> {
    positions.iter().find(|&&(_, e)| e > end).map(|&(_, e)| e)
}

/// The largest indexed-position start strictly before `start`, if any.
fn prev_position_start(positions: &[(usize, usize)], start: usize) -> Option<usize> {
    positions
        .iter()
        .rev()
        .find(|&&(s, _)| s < start)
        .map(|&(s, _)| s)
}

/// The smallest indexed-position start strictly after `start`, if any.
fn next_position_start(positions: &[(usize, usize)], start: usize) -> Option<usize> {
    positions.iter().find(|&&(s, _)| s > start).map(|&(s, _)| s)
}

/// The longest prefix of `text` whose cost does not exceed `limit`.
///
/// The returned slice is always aligned to a character boundary. An empty
/// prefix is returned when even the first character exceeds the limit; the
/// caller decides whether that is a configuration error.
pub fn truncate_to_cost(text: &str, unit: ChunkUnit, limit: usize) -> &str {
    truncate_to_cost_with(text, unit, limit, &DEFAULT_ESTIMATOR)
}

/// [`truncate_to_cost`] under an explicitly supplied estimator.
///
/// The terms path prices candidate ends from the single segmentation
/// interval table and spends real segmentations only on verification:
/// retreating to the previous interval end while over the limit,
/// advancing to the next interval end while under it, then a char-wise
/// walk confined to the boundary interval for maximality. The
/// whole-text table and a prefix segmentation can disagree only inside
/// the last partial token, so the verification count stays constant
/// where the old char-wise correction re-segmented per step.
pub fn truncate_to_cost_with<'a>(
    text: &'a str,
    unit: ChunkUnit,
    limit: usize,
    estimator: &TokenEstimator,
) -> &'a str {
    if limit == 0 || unit.cost_with(text, estimator) <= limit {
        return text;
    }

    // One segmentation serves both the proposal and every verification
    // retreat/advance target below.
    let term_positions: Vec<(usize, usize)> = if unit == ChunkUnit::Terms {
        position_token_ranges(text)
    } else {
        Vec::new()
    };
    let mut best = match unit {
        ChunkUnit::Tokens => {
            let (bounds, cum) = token_cost_table(text, estimator);
            let fit_chars = cum
                .partition_point(|&c| c.round() as usize <= limit)
                .saturating_sub(1);
            bounds[fit_chars.min(bounds.len() - 1)]
        }
        ChunkUnit::Terms => {
            if term_positions.is_empty() {
                0
            } else {
                let proposal_end = term_positions[(limit - 1).min(term_positions.len() - 1)].1;
                include_trailing_whitespace(text, proposal_end)
            }
        }
    };

    if unit == ChunkUnit::Terms {
        let positions = &term_positions;
        // Retreat by interval ends while the real prefix is over the
        // limit; each step is one verification segmentation.
        while best > 0 && position_count(&text[..best]) > limit {
            best = match prev_position_end(positions, best) {
                Some(prev) if prev < best => {
                    let candidate = include_trailing_whitespace(text, prev);
                    if candidate < best {
                        candidate
                    } else {
                        prev_char_boundary(text, best)
                    }
                }
                _ => prev_char_boundary(text, best),
            };
        }
        // Advance by interval ends while the next whole token still
        // fits; the first overshoot stops the walk.
        while best < text.len() {
            let Some(next) = next_position_end(positions, best) else {
                break;
            };
            let candidate = include_trailing_whitespace(text, next);
            if candidate <= best || position_count(&text[..candidate]) > limit {
                break;
            }
            best = candidate;
        }
        // Maximality inside the boundary interval: grow char-wise until
        // the next char crosses the limit. Whitespace runs are consumed
        // whole because they never add a position.
        best = include_trailing_whitespace(text, best);
        while best < text.len() {
            let next = next_char_boundary(text, best);
            if position_count(&text[..next]) > limit {
                break;
            }
            best = include_trailing_whitespace(text, next);
        }
        return &text[..best];
    }

    // Tokens: the table proposal lands on the last fitting char
    // boundary; verification absorbs f32 grouping differences between
    // the per-char table and whole-text estimation (and tokenizer
    // rounding at the final partial token).
    while best > 0 && unit.cost_with(&text[..best], estimator) > limit {
        best = prev_char_boundary(text, best);
    }
    while best < text.len() {
        let next = next_char_boundary(text, best);
        if unit.cost_with(&text[..next], estimator) > limit {
            break;
        }
        best = next;
    }
    &text[..best]
}

/// Number of indexed positions in `text`.
///
/// The original word and its auxiliary splits share one position
/// (`position_length == 0` marks the auxiliaries), so counting positions
/// keeps one source word at cost one while CJK dictionary segments each
/// keep their own.
fn position_count(text: &str) -> usize {
    segment_text(text, shared_jieba())
        .iter()
        .filter(|token| token.position_length == 1)
        .count()
}

/// The start of the longest suffix of `text` whose cost does not exceed
/// `limit`.
///
/// Used to carry an overlap of at most `limit` units from the end of the
/// previous piece. The returned index is always a character boundary. When
/// `limit` is zero the suffix is empty.
pub fn suffix_start_for_cost(text: &str, unit: ChunkUnit, limit: usize) -> usize {
    suffix_start_for_cost_with(text, unit, limit, &DEFAULT_ESTIMATOR)
}

/// [`suffix_start_for_cost`] under an explicitly supplied estimator.
///
/// Symmetric to [`truncate_to_cost_with`]: one interval table prices
/// the proposal, interval-start jumps verify it, and a char-wise walk
/// confined to the boundary interval restores maximality.
pub fn suffix_start_for_cost_with(
    text: &str,
    unit: ChunkUnit,
    limit: usize,
    estimator: &TokenEstimator,
) -> usize {
    if limit == 0 {
        return text.len();
    }
    let term_positions: Vec<(usize, usize)> = if unit == ChunkUnit::Terms {
        position_token_ranges(text)
    } else {
        Vec::new()
    };
    let mut start = match unit {
        ChunkUnit::Tokens => {
            let (bounds, cum) = token_cost_table(text, estimator);
            let total = cum.last().copied().unwrap_or(0.0);
            // Suffix cost is monotonic in the char index; binary search
            // the smallest index whose suffix fits.
            let fit = cum.partition_point(|&c| (total - c).round() as usize > limit);
            bounds[fit.min(bounds.len() - 1)]
        }
        ChunkUnit::Terms => {
            let proposal = if term_positions.len() <= limit {
                0
            } else {
                term_positions[term_positions.len() - limit].0
            };
            include_leading_whitespace(text, proposal)
        }
    };

    if unit == ChunkUnit::Terms {
        let positions = &term_positions;
        // Shrink by interval starts while the real suffix is over.
        while start < text.len() && position_count(&text[start..]) > limit {
            start = match next_position_start(positions, start) {
                Some(next) if next > start => {
                    let candidate = include_leading_whitespace(text, next);
                    if candidate > start {
                        candidate
                    } else {
                        next_char_boundary(text, start)
                    }
                }
                _ => next_char_boundary(text, start),
            };
        }
        // Grow by interval starts while the preceding token still fits.
        while start > 0 {
            let Some(prev) = prev_position_start(positions, start) else {
                break;
            };
            let candidate = include_leading_whitespace(text, prev);
            if candidate >= start || position_count(&text[candidate..]) > limit {
                break;
            }
            start = candidate;
        }
        // Maximality inside the boundary interval.
        start = include_leading_whitespace(text, start);
        while start > 0 {
            let prev = prev_char_boundary(text, start);
            if position_count(&text[prev..]) > limit {
                break;
            }
            start = include_leading_whitespace(text, prev);
        }
        return start;
    }

    // Tokens: boundary correction under the same estimator; suffix
    // subtraction can differ from a standalone f32 accumulation.
    while start < text.len() && unit.cost_with(&text[start..], estimator) > limit {
        start = next_char_boundary(text, start);
    }
    while start > 0 {
        let prev = prev_char_boundary(text, start);
        if unit.cost_with(&text[prev..], estimator) > limit {
            break;
        }
        start = prev;
    }
    start
}

/// Split `text` into char-aligned ranges that each fit `limit`.
///
/// The terminal budget primitive shared by every chunking path: each
/// returned range is non-empty, contiguous, fully covers `text`, stays on
/// character boundaries and costs at most `limit`. Callers only choose
/// where to prefer boundaries inside the guaranteed-to-fit prefix; the
/// budget enforcement itself lives here. A single character that still
/// exceeds the limit signals an unsatisfiable configuration.
pub fn split_to_fit(text: &str, unit: ChunkUnit, limit: usize) -> Vec<(usize, usize)> {
    split_to_fit_with(text, unit, limit, &DEFAULT_ESTIMATOR)
}

/// [`split_to_fit`] under an explicitly supplied estimator.
///
/// The terms path prices each segment from that segment's own single
/// segmentation: the proposal takes `limit` interval ends of the
/// remaining text, then verifies the standalone segment once and
/// retreats by segment-local interval ends while over the limit, so a
/// word cut at a segment boundary cannot drift the split.
pub fn split_to_fit_with(
    text: &str,
    unit: ChunkUnit,
    limit: usize,
    estimator: &TokenEstimator,
) -> Vec<(usize, usize)> {
    if text.is_empty() {
        return Vec::new();
    }
    if limit == 0 {
        return vec![(0, text.len())];
    }

    // One table for the whole text drives every segment boundary;
    // per-segment exact adjustment guards segmentation/rounding edges.
    let mut ranges = Vec::new();
    match unit {
        ChunkUnit::Tokens => {
            let (bounds, cum) = token_cost_table(text, estimator);
            let n_chars = bounds.len() - 1;
            let mut start_char = 0usize;
            while start_char < n_chars {
                let base = cum[start_char];
                let mut end_char = start_char
                    + cum[start_char..]
                        .partition_point(|&c| (c - base).round() as usize <= limit)
                        .saturating_sub(1);
                if end_char <= start_char {
                    end_char = start_char + 1;
                }
                end_char = end_char.min(n_chars);
                let mut end = bounds[end_char];
                let start = bounds[start_char];
                while end > start + text[start..].chars().next().map_or(0, |c| c.len_utf8())
                    && unit.cost_with(&text[start..end], estimator) > limit
                {
                    end = prev_char_boundary(text, end);
                }
                while end < text.len() {
                    let next = next_char_boundary(text, end);
                    if unit.cost_with(&text[start..next], estimator) > limit {
                        break;
                    }
                    end = next;
                }
                ranges.push((start, end));
                end_char = bounds
                    .binary_search(&end)
                    .unwrap_or_else(|_| text[..end].chars().count());
                start_char = end_char;
            }
        }
        ChunkUnit::Terms => {
            let mut start = 0usize;
            while start < text.len() {
                // Proposal from the remaining text's single segmentation:
                // take `limit` positions, then trailing whitespace.
                let remaining = position_token_ranges(&text[start..]);
                let mut end = if remaining.is_empty() {
                    text.len()
                } else {
                    let last = (limit.max(1) - 1).min(remaining.len() - 1);
                    include_trailing_whitespace(text, start + remaining[last].1)
                };
                if end <= start {
                    end = next_char_boundary(text, start);
                }
                // Verify the standalone segment; retreat by its own
                // interval ends while over the limit.
                while end > next_char_boundary(text, start)
                    && position_count(&text[start..end]) > limit
                {
                    let segment = position_token_ranges(&text[start..end]);
                    end = match prev_position_end(&segment, end - start) {
                        Some(prev) if start + prev < end => {
                            let candidate = include_trailing_whitespace(text, start + prev);
                            if candidate < end {
                                candidate
                            } else {
                                prev_char_boundary(text, end)
                            }
                        }
                        _ => prev_char_boundary(text, end),
                    };
                }
                // Grow to the next remaining interval end while it fits,
                // then char-wise inside the boundary interval.
                while end < text.len() {
                    let next = match remaining.iter().find(|&&(_, e)| start + e > end) {
                        Some(&(_, e)) => include_trailing_whitespace(text, start + e),
                        None => break,
                    };
                    if next <= end || position_count(&text[start..next]) > limit {
                        break;
                    }
                    end = next;
                }
                while end < text.len() {
                    let next = next_char_boundary(text, end);
                    let candidate = include_trailing_whitespace(text, next);
                    if position_count(&text[start..candidate]) > limit {
                        break;
                    }
                    end = candidate;
                }
                ranges.push((start, end));
                start = end;
            }
        }
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terms_count_positions_not_split_forms() {
        assert_eq!(ChunkUnit::Terms.cost("get_or_init"), 1);
        assert_eq!(ChunkUnit::Terms.cost("is_hidden"), 1);
        assert_eq!(ChunkUnit::Terms.cost("hello world"), 2);
    }

    #[test]
    fn token_and_term_units_are_distinct() {
        let text = "mov_read_tfra parses the track fragment box";
        assert!(ChunkUnit::Tokens.cost(text) > 0);
        assert!(ChunkUnit::Terms.cost(text) > 0);
    }

    #[test]
    fn cjk_is_not_one_term() {
        let text = "媒体服务器轨道片段";
        assert!(ChunkUnit::Terms.cost(text) > 1);
    }

    #[test]
    fn truncate_never_splits_a_character() {
        let text = "媒体服务器";
        let truncated = truncate_to_cost(text, ChunkUnit::Tokens, 2);
        assert!(text.starts_with(truncated));
        assert!(text.is_char_boundary(truncated.len()));
    }

    #[test]
    fn zero_limit_is_unbounded() {
        let text = "anything";
        assert!(ChunkUnit::Tokens.fits(text, 0));
        assert_eq!(truncate_to_cost(text, ChunkUnit::Tokens, 0), text);
    }

    /// Deterministic pseudo-random text over ASCII, CJK, code symbols
    /// and whitespace, generated from a fixed-seed LCG so the property
    /// sweep is reproducible run to run.
    fn property_texts() -> Vec<String> {
        const PALETTE: &[&str] = &[
            "a",
            "parse",
            "_track",
            "buf",
            "x1",
            "_",
            "(",
            ")",
            "{",
            "}",
            "+",
            "*",
            ";",
            " ",
            "  ",
            "\n",
            "\t",
            "\u{5a92}",
            "\u{670d}",
            "\u{8f68}",
            "\u{9053}",
            "\u{7247}",
            "\u{6bb5}",
            "fn ",
            "->",
            "::",
            "get_or_init",
            "HTTP2",
        ];
        let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as usize
        };
        let mut texts = vec![
            String::new(),
            " ".to_string(),
            "\u{5a92}".to_string(),
            "a".to_string(),
        ];
        for _ in 0..110 {
            let pieces = next() % 60;
            let mut text = String::new();
            for _ in 0..pieces {
                text.push_str(PALETTE[next() % PALETTE.len()]);
            }
            texts.push(text);
        }
        texts
    }

    fn next_char_end(text: &str, byte: usize) -> usize {
        byte + text[byte..].chars().next().map_or(0, |ch| ch.len_utf8())
    }

    fn prev_char_start(text: &str, byte: usize) -> usize {
        byte - text[..byte]
            .chars()
            .next_back()
            .map_or(0, |ch| ch.len_utf8())
    }

    #[test]
    fn truncate_property_sweep() {
        for text in property_texts() {
            for unit in [ChunkUnit::Tokens, ChunkUnit::Terms] {
                for limit in [1usize, 2, 3, 7, 16, 40] {
                    let prefix = truncate_to_cost(&text, unit, limit);
                    assert!(
                        text.is_char_boundary(prefix.len()),
                        "prefix must end on a char boundary: {text:?} limit {limit}"
                    );
                    assert!(
                        unit.cost(prefix) <= limit,
                        "prefix cost {} exceeds limit {limit} for {text:?} ({unit:?})",
                        unit.cost(prefix)
                    );
                    if prefix.len() < text.len() {
                        let next = next_char_end(&text, prefix.len());
                        assert!(
                            unit.cost(&text[..next]) > limit,
                            "prefix not maximal for limit {limit}: {text:?} ({unit:?})"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn suffix_property_sweep() {
        for text in property_texts() {
            for unit in [ChunkUnit::Tokens, ChunkUnit::Terms] {
                for limit in [1usize, 2, 3, 7, 16, 40] {
                    let start = suffix_start_for_cost(&text, unit, limit);
                    assert!(
                        text.is_char_boundary(start),
                        "suffix must start on a char boundary: {text:?} limit {limit}"
                    );
                    assert!(
                        unit.cost(&text[start..]) <= limit,
                        "suffix cost {} exceeds limit {limit} for {text:?} ({unit:?})",
                        unit.cost(&text[start..])
                    );
                    if start > 0 {
                        let prev = prev_char_start(&text, start);
                        assert!(
                            unit.cost(&text[prev..]) > limit,
                            "suffix not maximal for limit {limit}: {text:?} ({unit:?})"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn split_property_sweep() {
        for text in property_texts() {
            for unit in [ChunkUnit::Tokens, ChunkUnit::Terms] {
                for limit in [1usize, 2, 3, 7, 16, 40] {
                    let ranges = split_to_fit(&text, unit, limit);
                    if text.is_empty() {
                        assert!(ranges.is_empty(), "empty text splits to nothing");
                        continue;
                    }
                    assert_eq!(ranges.first().map(|r| r.0), Some(0), "coverage starts at 0");
                    assert_eq!(
                        ranges.last().map(|r| r.1),
                        Some(text.len()),
                        "coverage ends at text len for {text:?}"
                    );
                    for window in ranges.windows(2) {
                        assert_eq!(window[0].1, window[1].0, "ranges are contiguous");
                    }
                    for (start, end) in &ranges {
                        assert!(start < end, "ranges are non-empty");
                        assert!(text.is_char_boundary(*start) && text.is_char_boundary(*end));
                        let segment = &text[*start..*end];
                        let single_char = segment.chars().count() == 1;
                        assert!(
                            single_char || unit.cost(segment) <= limit,
                            "segment cost {} exceeds limit {limit} for {text:?} ({unit:?})",
                            unit.cost(segment)
                        );
                    }
                }
            }
        }
    }

    /// Long CJK runs and long identifiers exercise the boundary interval
    /// where whole-text and prefix segmentations disagree; the maximal
    /// prefix must still be exact at every small limit.
    #[test]
    fn truncate_long_runs_stay_maximal() {
        let texts = [
            "\u{5a92}\u{4f53}\u{670d}\u{52a1}\u{5668}\u{8f68}\u{9053}\u{7247}\u{6bb5}".repeat(24),
            "get_or_init_".repeat(30) + "tail",
            "\u{5357}\u{4eac}\u{5e02}\u{957f}\u{6c5f}\u{5927}\u{6865}".repeat(16),
        ];
        for text in &texts {
            for limit in [1usize, 2, 3, 5, 8, 13, 21] {
                let prefix = truncate_to_cost(text, ChunkUnit::Terms, limit);
                assert!(text.is_char_boundary(prefix.len()));
                assert!(
                    ChunkUnit::Terms.cost(prefix) <= limit,
                    "prefix cost {} exceeds limit {limit} for {text:?}",
                    ChunkUnit::Terms.cost(prefix)
                );
                if prefix.len() < text.len() {
                    let next = next_char_end(text, prefix.len());
                    assert!(
                        ChunkUnit::Terms.cost(&text[..next]) > limit,
                        "prefix not maximal for limit {limit}: {text:?}"
                    );
                }
                let suffix_start = suffix_start_for_cost(text, ChunkUnit::Terms, limit);
                assert!(ChunkUnit::Terms.cost(&text[suffix_start..]) <= limit);
                if suffix_start > 0 {
                    let prev = prev_char_start(text, suffix_start);
                    assert!(
                        ChunkUnit::Terms.cost(&text[prev..]) > limit,
                        "suffix not maximal for limit {limit}: {text:?}"
                    );
                }
                let ranges = split_to_fit(text, ChunkUnit::Terms, limit);
                assert_eq!(ranges.first().map(|r| r.0), Some(0));
                assert_eq!(ranges.last().map(|r| r.1), Some(text.len()));
                for (start, end) in &ranges {
                    let segment = &text[*start..*end];
                    assert!(
                        segment.chars().count() == 1 || ChunkUnit::Terms.cost(segment) <= limit,
                        "segment cost {} exceeds limit {limit}",
                        ChunkUnit::Terms.cost(segment)
                    );
                }
            }
        }
    }

    #[test]
    fn estimator_variant_prices_tokens_by_the_supplied_estimator() {
        let text = "hello world this is a longer piece of code";
        let dense = TokenEstimator::new(1.0, 1.0);
        let sparse = TokenEstimator::new(1.0, 0.05);
        assert!(
            ChunkUnit::Tokens.cost_with(text, &dense) > ChunkUnit::Tokens.cost_with(text, &sparse)
        );
        let prefix = truncate_to_cost_with(text, ChunkUnit::Tokens, 8, &dense);
        assert!(ChunkUnit::Tokens.cost_with(prefix, &dense) <= 8);
        let ranges = split_to_fit_with(text, ChunkUnit::Tokens, 8, &dense);
        for (start, end) in &ranges {
            let segment = &text[*start..*end];
            assert!(
                segment.chars().count() == 1 || ChunkUnit::Tokens.cost_with(segment, &dense) <= 8
            );
        }
    }

    #[test]
    fn truncated_prefix_fits_and_cannot_grow_by_one_char() {
        let text = "媒体服务器 parse_stts track fragment box 轨道片段 run";
        for unit in [ChunkUnit::Tokens, ChunkUnit::Terms] {
            for limit in 1..unit.cost(text) {
                let prefix = truncate_to_cost(text, unit, limit);
                assert!(text.is_char_boundary(prefix.len()));
                assert!(unit.cost(prefix) <= limit);
                if prefix.len() < text.len() {
                    let next = prefix.len()
                        + text[prefix.len()..]
                            .chars()
                            .next()
                            .map(|character| character.len_utf8())
                            .unwrap_or(0);
                    assert!(
                        unit.cost(&text[..next]) > limit,
                        "prefix for limit {limit} is not maximal"
                    );
                }
            }
        }
    }
}
