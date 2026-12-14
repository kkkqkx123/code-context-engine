use super::scores::{combine_aggregate_scores, merge_sources, normalize_sub_queries};
use crate::query::types::{SearchResult, SearchSources, SubQuery};
use cce_config::modules::search::AggregationScoreStrategy;

#[test]
fn test_coordinator_creation() {
    // This test would require mock components
    // For now, we just verify the structure compiles
}

#[test]
fn noisy_or_rewards_repeated_hits_and_stays_bounded() {
    let strategy = AggregationScoreStrategy::NoisyOr;
    let first = combine_aggregate_scores(0.0, 0.5, strategy);
    assert!((first - 0.5).abs() < 1e-6);
    let second = combine_aggregate_scores(first, 0.5, strategy);
    assert!(second > first, "a second hit must raise the score");
    assert!((second - 0.75).abs() < 1e-6);
    // Monotone and bounded no matter how many sub-queries agree.
    let mut acc = 0.0;
    for _ in 0..64 {
        acc = combine_aggregate_scores(acc, 0.9, strategy);
        assert!((0.0..=1.0).contains(&acc));
    }
    assert!(acc <= 1.0);
}

#[test]
fn out_of_range_scores_are_clamped_before_combining() {
    let strategy = AggregationScoreStrategy::NoisyOr;
    let score = combine_aggregate_scores(0.4, 2.0, strategy);
    assert!((0.0..=1.0).contains(&score));
    assert!(score > 0.4);
}

#[test]
fn max_strategy_keeps_the_strongest_contribution() {
    let strategy = AggregationScoreStrategy::Max;
    assert!((combine_aggregate_scores(0.3, 0.6, strategy) - 0.6).abs() < 1e-6);
    assert!((combine_aggregate_scores(0.8, 0.6, strategy) - 0.8).abs() < 1e-6);
    assert!((combine_aggregate_scores(0.2, 2.0, strategy) - 0.999).abs() < 1e-6);
}

#[test]
fn duplicate_sub_queries_are_collapsed_in_order() {
    let sub = SubQuery {
        text: "auth flow".to_string(),
        sources: SearchSources::default(),
        weight: 0.8,
    };
    let different = SubQuery {
        text: "login".to_string(),
        sources: SearchSources::default(),
        weight: 0.8,
    };
    let normalized = normalize_sub_queries(&[sub.clone(), different, sub]);
    assert_eq!(normalized.len(), 2);
    assert_eq!(normalized[0].text, "auth flow");
    assert_eq!(normalized[1].text, "login");
}

#[test]
fn merged_entry_keeps_both_provenance_labels() {
    let mut target = SearchResult {
        sources: vec!["vector".to_string()],
        ..Default::default()
    };
    let other = SearchResult {
        sources: vec!["bm25".to_string(), "vector".to_string()],
        ..Default::default()
    };
    merge_sources(&mut target, &other);
    assert_eq!(
        target.sources,
        vec!["vector".to_string(), "bm25".to_string()]
    );
}
