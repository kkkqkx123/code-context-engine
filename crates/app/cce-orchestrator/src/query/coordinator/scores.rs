//! Aggregate score combination.

use std::collections::HashSet;

use super::super::types::SubQuery;

/// Combine two sub-query contributions that share one dedup key.
///
/// `Max` keeps the strongest contribution (historical behaviour). `NoisyOr`
/// treats each contribution as independent evidence and accumulates it:
/// `1 - (1 - a)(1 - b)`, so a second sub-query hitting the same entity always
/// raises its score while the result stays in `[0, 1]` — which is what keeps
/// the single global `result.min_score` comparable with single-query scores.
/// Both strategies sanitize contributions into the same bounded domain; API
/// weights are restricted to `(0, 1]` so evidence stays comparable.
///
/// Public so offline evaluations can measure the shipped formula instead of
/// keeping a copy that drifts: the benchmark baseline has to move when this
/// changes.
pub fn combine_aggregate_scores(
    current: f32,
    contribution: f32,
    strategy: cce_config::modules::search::AggregationScoreStrategy,
) -> f32 {
    use cce_config::modules::search::AggregationScoreStrategy;
    let current = sanitize_aggregate_score(current);
    let contribution = sanitize_aggregate_score(contribution);
    match strategy {
        AggregationScoreStrategy::Max => current.max(contribution),
        AggregationScoreStrategy::NoisyOr => {
            let acc = 1.0 - (1.0 - current) * (1.0 - contribution);
            acc.clamp(0.0, 1.0)
        }
    }
}

pub(crate) fn sanitize_aggregate_score(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 0.999)
    } else {
        0.0
    }
}

/// Collapse identical sub-queries while preserving caller order.
///
/// Repeating one query must not be counted as independent evidence, and it
/// must not pay the retrieval cost twice.
pub(crate) fn normalize_sub_queries(sub_queries: &[SubQuery]) -> Vec<SubQuery> {
    let mut seen = HashSet::new();
    sub_queries
        .iter()
        .filter(|sub| {
            let key = (sub.text.clone(), sub.sources, sub.weight.to_bits());
            seen.insert(key)
        })
        .cloned()
        .collect()
}

/// Union the `sources` of two hits merged onto one dedup key.
pub(crate) fn merge_sources(
    target: &mut crate::query::types::SearchResult,
    other: &crate::query::types::SearchResult,
) {
    for source in &other.sources {
        if !target.sources.contains(source) {
            target.sources.push(source.clone());
        }
    }
}
