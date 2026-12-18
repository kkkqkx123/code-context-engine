//! Budget units shared by every chunking path.
//!
//! A chunk limit is only meaningful together with the unit it is measured
//! in. The embedding path counts estimated tokens; the keyword path counts
//! the terms the index tokenizer will produce. Both the splitter and the
//! injection must use the same unit as the limit they are checked against,
//! otherwise a text can pass one check and fail the other.

use cce_utils::token_estimation::estimate_tokens;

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
    /// The cost of `text` in this unit.
    pub fn cost(self, text: &str) -> usize {
        match self {
            Self::Tokens => estimate_tokens(text),
            // One position per indexed term: a source word and its
            // identifier splits share a position, so one word costs one no
            // matter how many forms the index keeps for it. CJK dictionary
            // segments each own a position and keep their granularity.
            Self::Terms => position_count(text),
        }
    }

    /// Whether `text` fits a limit expressed in this unit.
    ///
    /// A limit of zero disables the check.
    pub fn fits(self, text: &str, limit: usize) -> bool {
        limit == 0 || self.cost(text) <= limit
    }
}

/// The longest prefix of `text` whose cost does not exceed `limit`.
///
/// The returned slice is always aligned to a character boundary. An empty
/// prefix is returned when even the first character exceeds the limit; the
/// caller decides whether that is a configuration error.
/// Per-character token-estimate weights mirroring the heuristic in
/// `estimate_tokens` exactly (ASCII fast path and mixed-text path have
/// different control-character handling; both are replicated here so
/// prefix costs computed from the table match whole-text estimates).
fn char_token_weight(ch: char, ascii_only: bool) -> f32 {
    if ascii_only {
        if ch == ' ' || ch == '\t' || ch == '\n' {
            0.2
        } else if ch.is_ascii_punctuation() {
            1.0
        } else {
            0.25
        }
    } else if ch == ' ' || ch == '\t' || ch == '\n' {
        0.2
    } else if ch.is_ascii() {
        if ch.is_ascii_whitespace() || ch.is_ascii_control() {
            0.0
        } else if ch.is_ascii_punctuation() {
            1.0
        } else {
            0.25
        }
    } else {
        // CJK and other non-ASCII characters both weigh 1.0.
        1.0
    }
}

/// Char-boundary byte offsets plus cumulative token weights per char:
/// `cum[k]` is the unrounded estimated cost of the first `k` chars.
fn token_cost_table(text: &str) -> (Vec<usize>, Vec<f32>) {
    let ascii_only = text.is_ascii();
    let mut bounds = Vec::with_capacity(text.len() + 1);
    let mut cum = Vec::with_capacity(text.len() + 1);
    bounds.push(0);
    cum.push(0.0f32);
    let mut acc = 0.0f32;
    for (_, ch) in text.char_indices() {
        acc += char_token_weight(ch, ascii_only);
        cum.push(acc);
        bounds.push(bounds.last().copied().unwrap_or(0) + ch.len_utf8());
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

/// The longest prefix of `text` whose cost does not exceed `limit`.
///
/// The returned slice is always aligned to a character boundary. An empty
/// prefix is returned when even the first character exceeds the limit; the
/// caller decides whether that is a configuration error.
///
/// One cost table is built per call (token weights per char, or one
/// segmentation for terms) instead of re-pricing every binary-search
/// probe from scratch; exact-cost adjustment at the boundary absorbs
/// any table/whole-text disagreement (segmentation edges, rounding).
pub fn truncate_to_cost(text: &str, unit: ChunkUnit, limit: usize) -> &str {
    if limit == 0 || unit.cost(text) <= limit {
        return text;
    }

    let mut best = match unit {
        ChunkUnit::Tokens => {
            let (bounds, cum) = token_cost_table(text);
            let fit_chars = cum.partition_point(|&c| c.round() as usize <= limit);
            bounds[fit_chars.min(bounds.len() - 1)]
        }
        ChunkUnit::Terms => {
            let positions = position_token_ranges(text);
            let mut end = if limit == 0 || positions.is_empty() {
                0
            } else {
                positions[(limit - 1).min(positions.len() - 1)].1
            };
            // Trailing whitespace costs no position; include it.
            while end < text.len() {
                let ch = text[end..].chars().next().unwrap_or_default();
                if !ch.is_whitespace() {
                    break;
                }
                end += ch.len_utf8();
            }
            end
        }
    };

    // Exact adjustment: walk back while over the limit, then forward
    // while the next char still fits (maximality).
    while best > 0 && unit.cost(&text[..best]) > limit {
        best = prev_char_boundary(text, best);
    }
    while best < text.len() {
        let next = next_char_boundary(text, best);
        let next_ch = text[best..].chars().next().unwrap_or_default();
        if unit == ChunkUnit::Terms && next_ch.is_whitespace() {
            // Whitespace never adds a position.
            best = next;
            continue;
        }
        if unit.cost(&text[..next]) > limit {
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
    if limit == 0 {
        return text.len();
    }
    let mut start = match unit {
        ChunkUnit::Tokens => {
            let (bounds, cum) = token_cost_table(text);
            let total = cum.last().copied().unwrap_or(0.0);
            // Suffix cost is monotonic in the char index; binary search
            // the smallest index whose suffix fits.
            let fit = cum.partition_point(|&c| (total - c).round() as usize > limit);
            bounds[fit.min(bounds.len() - 1)]
        }
        ChunkUnit::Terms => {
            let positions = position_token_ranges(text);
            let mut start = if positions.len() <= limit {
                0
            } else {
                positions[positions.len() - limit].0
            };
            // Leading whitespace costs no position; include it.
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
    };

    // Exact adjustment at the boundary (see truncate_to_cost).
    while start < text.len() && unit.cost(&text[start..]) > limit {
        start = next_char_boundary(text, start);
    }
    while start > 0 {
        let prev = prev_char_boundary(text, start);
        if unit.cost(&text[prev..]) > limit {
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
            let (bounds, cum) = token_cost_table(text);
            let n_chars = bounds.len() - 1;
            let mut start_char = 0usize;
            while start_char < n_chars {
                let base = cum[start_char];
                let mut end_char = start_char
                    + cum[start_char..].partition_point(|&c| (c - base).round() as usize <= limit);
                if end_char <= start_char {
                    end_char = start_char + 1;
                }
                end_char = end_char.min(n_chars);
                let mut end = bounds[end_char];
                let start = bounds[start_char];
                while end > start + text[start..].chars().next().map_or(0, |c| c.len_utf8())
                    && unit.cost(&text[start..end]) > limit
                {
                    end = prev_char_boundary(text, end);
                }
                while end < text.len() {
                    let next = next_char_boundary(text, end);
                    if unit.cost(&text[start..next]) > limit {
                        break;
                    }
                    end = next;
                }
                ranges.push((start, end));
                start_char = text[..end].chars().count();
            }
        }
        ChunkUnit::Terms => {
            let positions = position_token_ranges(text);
            let mut start = 0usize;
            let mut pos_idx = 0usize;
            while start < text.len() {
                let mut end = if pos_idx >= positions.len() {
                    text.len()
                } else {
                    let take = limit.max(1);
                    let last = (pos_idx + take - 1).min(positions.len() - 1);
                    let mut e = positions[last].1;
                    while e < text.len() {
                        let ch = text[e..].chars().next().unwrap_or_default();
                        if !ch.is_whitespace() {
                            break;
                        }
                        e += ch.len_utf8();
                    }
                    e
                };
                if end <= start {
                    end = next_char_boundary(text, start);
                }
                while end > next_char_boundary(text, start) && unit.cost(&text[start..end]) > limit
                {
                    end = prev_char_boundary(text, end);
                }
                while end < text.len() {
                    let next = next_char_boundary(text, end);
                    let next_ch = text[end..].chars().next().unwrap_or_default();
                    if next_ch.is_whitespace() {
                        end = next;
                        continue;
                    }
                    if unit.cost(&text[start..next]) > limit {
                        break;
                    }
                    end = next;
                }
                ranges.push((start, end));
                while pos_idx < positions.len() && positions[pos_idx].1 <= end {
                    pos_idx += 1;
                }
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
            "a", "parse", "_track", "buf", "x1", "_", "(", ")", "{", "}", "+", "*", ";",
            " ", "  ", "\n", "\t", "\u{5a92}", "\u{670d}", "\u{8f68}", "\u{9053}", "\u{7247}", "\u{6bb5}",
            "fn ", "->", "::", "get_or_init", "HTTP2",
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
        byte + text[byte..]
            .chars()
            .next()
            .map_or(0, |ch| ch.len_utf8())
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
