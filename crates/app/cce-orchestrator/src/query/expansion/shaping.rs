//! Expansion shaping parameters.

use super::super::annotation::RelationAnnotationConfig;

#[derive(Debug, Clone, Copy)]
pub struct ExpansionShaping {
    /// Maximum seed entities taken from one hit line range.
    pub max_seeds: usize,
    /// Lines kept on each side of a callsite anchor.
    pub context_lines: usize,
    /// Whole-body token budget for one expansion unit.
    pub max_unit_tokens: usize,
}

impl Default for ExpansionShaping {
    fn default() -> Self {
        Self {
            max_seeds: 4,
            context_lines: 1,
            max_unit_tokens: 512,
        }
    }
}

impl From<&RelationAnnotationConfig> for ExpansionShaping {
    fn from(config: &RelationAnnotationConfig) -> Self {
        Self {
            max_seeds: config.max_seeds_per_hit.max(1),
            context_lines: config.callsite_context_lines,
            max_unit_tokens: config.max_expansion_unit_tokens.max(1),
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
