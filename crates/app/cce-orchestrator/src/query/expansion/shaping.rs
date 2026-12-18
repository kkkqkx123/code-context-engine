//! Expansion shaping parameters.

use super::super::annotation::RelationAnnotationConfig;

#[derive(Debug, Clone)]
pub struct ExpansionShaping {
    /// Maximum seed entities taken from one hit line range.
    pub max_seeds: usize,
    /// Lines kept on each side of a callsite anchor.
    pub context_lines: usize,
    /// Whole-body token budget for one expansion unit.
    pub max_unit_tokens: usize,
    /// Token estimator assembled from the embedding model.
    pub token_estimator: std::sync::Arc<cce_utils::token_estimation::TokenEstimator>,
}

impl Default for ExpansionShaping {
    fn default() -> Self {
        Self {
            max_seeds: 4,
            context_lines: 1,
            max_unit_tokens: 512,
            token_estimator: std::sync::Arc::new(
                cce_utils::token_estimation::TokenEstimator::default(),
            ),
        }
    }
}

impl From<&RelationAnnotationConfig> for ExpansionShaping {
    fn from(config: &RelationAnnotationConfig) -> Self {
        Self {
            max_seeds: config.max_seeds_per_hit.max(1),
            context_lines: config.callsite_context_lines,
            max_unit_tokens: config.max_expansion_unit_tokens.max(1),
            token_estimator: std::sync::Arc::clone(&config.token_estimator),
        }
    }
}
/// Head lines kept in a window excerpt (signature + first statements).
pub(crate) const EXCERPT_HEAD_LINES: usize = 24;
/// Tail lines kept in a window excerpt.
pub(crate) const EXCERPT_TAIL_LINES: usize = 4;
/// Call-shaped middle lines kept in a window excerpt as behaviour context.
/// Only lines the head/tail windows already dropped are candidates, and the
/// first matches win, so long methods surface their early call sites.
pub(crate) const EXCERPT_CALL_LINES: usize = 8;
