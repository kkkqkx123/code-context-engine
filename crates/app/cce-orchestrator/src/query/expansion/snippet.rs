//! Window excerpt helpers.

use super::shaping::*;

pub(crate) fn is_call_like_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    if trimmed.is_empty()
        || trimmed.starts_with("//")
        || trimmed.starts_with("/*")
        || trimmed.starts_with('*')
        || trimmed.starts_with('#')
    {
        return false;
    }
    let Some(paren) = trimmed.find('(') else {
        return false;
    };
    trimmed[..paren]
        .trim_end()
        .chars()
        .next_back()
        .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == ')' || c == ']')
}

/// Downgrade an oversized unit body to a signature-preserving excerpt.
///
/// Returns `None` when the body fits the token budget or is too short to
/// window meaningfully, so the caller keeps the original text. Otherwise
/// the head (signature + first statements) and tail windows are kept, plus
/// up to [`EXCERPT_CALL_LINES`] call-shaped lines from the dropped middle
/// as behaviour context. Each dropped run is replaced by its own marker
/// line, so renderers stay honest about every cut.
pub(crate) fn window_excerpt(
    code: &str,
    max_tokens: usize,
    estimator: &cce_utils::token_estimation::TokenEstimator,
) -> Option<String> {
    if estimator.estimate_text(code) <= max_tokens.max(1) {
        return None;
    }
    let lines: Vec<&str> = code.lines().collect();
    let total = lines.len();
    if total <= EXCERPT_HEAD_LINES + EXCERPT_TAIL_LINES + 1 {
        return None;
    }
    let mut kept = vec![false; total];
    for line in &mut kept[..EXCERPT_HEAD_LINES.min(total)] {
        *line = true;
    }
    for line in &mut kept[total - EXCERPT_TAIL_LINES.min(total)..] {
        *line = true;
    }
    let mut added = 0;
    for (index, line) in lines.iter().enumerate() {
        if added >= EXCERPT_CALL_LINES {
            break;
        }
        if kept[index] {
            continue;
        }
        if is_call_like_line(line) {
            kept[index] = true;
            added += 1;
        }
    }
    let mut out = String::with_capacity(code.len());
    let mut index = 0;
    let mut omitted_any = false;
    while index < total {
        if kept[index] {
            let mut end = index + 1;
            while end < total && kept[end] {
                end += 1;
            }
            out.push_str(&lines[index..end].join("\n"));
            out.push('\n');
            index = end;
        } else {
            let mut end = index + 1;
            while end < total && !kept[end] {
                end += 1;
            }
            out.push_str(&format!(
                "... excerpt: lines {}-{} of {} omitted ...\n",
                index + 1,
                end,
                total
            ));
            omitted_any = true;
            index = end;
        }
    }
    if !omitted_any {
        return None;
    }
    out.pop();
    Some(out)
}
