//! Token estimation for mixed-language text
//!
//! Thin forwarding over the shared llm-suite implementation so batch budgets
//! and provider fallbacks agree on one counting rule. CCE-specific helpers
//! (budget truncation) stay here.

pub use llm_suite_token::estimation::{SYMBOL_FACTOR, TokenEstimator};

/// Deterministic fingerprint of an estimator's counting rule: every
/// coefficient bit pattern, the fixed overheads, and the resolved
/// tokenizer identity (absent for the coefficient heuristic).
///
/// Pipeline fingerprints fold this in so changing the tokenizer or any
/// coefficient invalidates previously indexed chunks and triggers a
/// regeneration sweep.
pub fn estimator_fingerprint(estimator: &TokenEstimator) -> String {
    let mut material = String::with_capacity(160);
    for value in [
        estimator.cjk_factor,
        estimator.latin_factor,
        estimator.symbol_factor,
        estimator.whitespace_factor,
        estimator.other_unicode_factor,
        estimator.image_pixels_per_token,
    ] {
        material.push_str(&value.to_bits().to_string());
        material.push(',');
    }
    for value in [
        estimator.message_overhead,
        estimator.tool_overhead,
        estimator.image_base_tokens,
        estimator.remote_image_tokens,
        estimator.attachment_overhead,
    ] {
        material.push_str(&value.to_string());
        material.push(',');
    }
    material.push_str(estimator.tokenizer_id().unwrap_or("heuristic"));
    crate::hash::calculate_hash(material.as_bytes())
}

/// Conservative share of a token budget kept under the coefficient
/// heuristic, applied at the budget layer (admission limits and chunk
/// content limits) rather than inside the estimator: heuristic counts
/// can understate a real tokenizer, so budgets keep a margin instead
/// of trusting the point estimate exactly at the limit. A resolved
/// real tokenizer needs no margin.
pub const HEURISTIC_SAFETY_NUM: usize = 9;
pub const HEURISTIC_SAFETY_DEN: usize = 10;

/// The effective budget for `limit` under `estimator`: unchanged with a
/// resolved tokenizer, scaled down (ceiling) under the heuristic.
/// A zero limit keeps its disabled meaning.
pub fn effective_token_limit(limit: usize, estimator: &TokenEstimator) -> usize {
    if limit == 0 || estimator.tokenizer_id().is_some() {
        return limit;
    }
    limit
        .saturating_mul(HEURISTIC_SAFETY_NUM)
        .div_ceil(HEURISTIC_SAFETY_DEN)
}

/// Proportional cut applied per truncation round (80% = 4/5 of current length)
const TRUNCATE_RATIO_NUM: usize = 4;
const TRUNCATE_RATIO_DEN: usize = 5;

/// Never truncate below this byte length; shorter text that still fails
/// should surface as an error rather than be shaved to nothing.
const MIN_TRUNCATED_LEN: usize = 2_000;

/// Outcome of [`truncate_to_token_budget`].
#[derive(Debug, Clone)]
pub struct TruncationResult {
    /// The (possibly shortened) text
    pub text: String,
    /// Whether any content was removed
    pub truncated: bool,
    /// Byte length before truncation
    pub original_len: usize,
    /// Byte length after truncation
    pub final_len: usize,
    /// Estimated tokens before truncation
    pub original_estimate: usize,
}

/// Proportionally truncate text until its token estimate fits `max_tokens`.
///
/// The estimator can underestimate code-dense text, so instead of trusting a
/// single absolute split the loop cuts the text to 80% of its current length
/// (aligned to the last line boundary at or before the target) and re-estimates,
/// repeating until the estimate fits or the minimum length floor is reached.
/// A final `find_split_point` pass guarantees an absolute cut when the floor is
/// hit while the estimate is still over budget.
pub fn truncate_to_token_budget(text: &str, max_tokens: usize) -> TruncationResult {
    truncate_to_token_budget_with(text, max_tokens, &TokenEstimator::default())
}

/// [`truncate_to_token_budget`] under an explicitly supplied estimator,
/// so truncation agrees with the chunk budgets of the owning model.
pub fn truncate_to_token_budget_with(
    text: &str,
    max_tokens: usize,
    estimator: &TokenEstimator,
) -> TruncationResult {
    let original_len = text.len();
    let original_estimate = estimator.estimate_text(text);

    if original_estimate <= max_tokens {
        return TruncationResult {
            text: text.to_string(),
            truncated: false,
            original_len,
            final_len: original_len,
            original_estimate,
        };
    }

    let mut current = text.to_string();
    while estimator.estimate_text(&current) > max_tokens {
        let target = crate::text::floor_char_boundary(
            &current,
            current.len() * TRUNCATE_RATIO_NUM / TRUNCATE_RATIO_DEN,
        );
        if target < MIN_TRUNCATED_LEN {
            break;
        }
        let cut = current[..target]
            .rfind('\n')
            .map(|p| p + 1)
            .unwrap_or(target);
        tracing::info!(
            from_bytes = current.len(),
            to_bytes = cut,
            estimate = estimator.estimate_text(&current),
            max_tokens,
            "Text over token budget, truncating proportionally at line boundary"
        );
        current = current[..cut].trim_end().to_string();
    }

    if estimator.estimate_text(&current) > max_tokens {
        let split = estimator.find_split_point(&current, max_tokens);
        let split = crate::text::floor_char_boundary(&current, split);
        tracing::info!(
            from_bytes = current.len(),
            to_bytes = split,
            max_tokens,
            "Proportional truncation hit floor, applying absolute split"
        );
        current = current[..split].to_string();
    }

    let final_len = current.len();
    TruncationResult {
        text: current,
        truncated: final_len < original_len,
        original_len,
        final_len,
        original_estimate,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_estimator_fingerprint_tracks_coefficients() {
        let base = estimator_fingerprint(&TokenEstimator::default());
        assert_eq!(base, estimator_fingerprint(&TokenEstimator::default()));
        assert_ne!(
            base,
            estimator_fingerprint(&TokenEstimator::new(0.5, 0.25)),
            "a coefficient change must change the fingerprint"
        );
        assert_ne!(
            base,
            estimator_fingerprint(&TokenEstimator::new(1.0, 0.3)),
            "a latin factor change must change the fingerprint"
        );
    }

    #[test]
    fn test_empty_text() {
        assert_eq!(TokenEstimator::default().estimate_text(""), 0);
    }

    #[test]
    fn test_ascii_text() {
        let text = "Hello World";
        let tokens = TokenEstimator::default().estimate_text(text);
        assert!((2..=4).contains(&tokens), "tokens: {}", tokens);
    }

    #[test]
    fn test_truncate_noop_within_budget() {
        let text = "short text";
        let result = truncate_to_token_budget(text, 8192);
        assert!(!result.truncated);
        assert_eq!(result.text, text);
        assert_eq!(result.original_len, result.final_len);
    }

    #[test]
    fn test_truncate_over_budget_fits_after_loop() {
        let text = "fn example() {\n    let x = compute(a, b, c);\n}\n".repeat(3000);
        let max_tokens = 7200;
        let result = truncate_to_token_budget(&text, max_tokens);
        assert!(result.truncated);
        assert!(result.final_len < result.original_len);
        assert!(
            TokenEstimator::default().estimate_text(&result.text) <= max_tokens,
            "truncated text must fit budget"
        );
        assert!(result.text.is_char_boundary(result.text.len()));
    }

    #[test]
    fn test_truncate_absolute_split_when_below_floor() {
        let text = "a".repeat(2000);
        let result = truncate_to_token_budget(&text, 50);
        assert!(result.truncated);
        assert!(TokenEstimator::default().estimate_text(&result.text) <= 50);
    }
}
