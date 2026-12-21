//! Recall budget for adaptive over-fetch and refill.
//!
//! Strategies call this pure component to translate a target limit, a flag
//! describing whether a post-retrieval filter is active, and the configured
//! budget into a deterministic fetch plan. The plan drives a bounded refill
//! loop in the strategy layer; no IO or query state lives here.

use crate::query::types::RecallConfig;

/// Deterministic fetch plan for one recall path.
///
/// With no active post-filter the plan is a single round that fetches exactly
/// `limit`, so unfiltered queries pay no amplification. With an active filter
/// the first round is widened and later rounds append `step` candidates,
/// clamped to `max_fetch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecallBudget {
    first_fetch: usize,
    step: usize,
    max_rounds: usize,
    max_fetch: usize,
}

impl RecallBudget {
    /// Build a fetch plan.
    ///
    /// `has_post_filter` is true when glob patterns or a directory prefix can
    /// drop candidates after retrieval. Content-type and category markers are
    /// indexed filters pushed into storage, so they do not count here.
    pub fn new(limit: usize, has_post_filter: bool, config: &RecallConfig) -> Self {
        let limit = limit.max(1);
        if !has_post_filter {
            return Self {
                first_fetch: limit,
                step: 0,
                max_rounds: 1,
                max_fetch: limit,
            };
        }
        let factor = config.over_fetch_factor.max(1);
        let first_fetch = limit.saturating_mul(factor).max(limit.saturating_add(16));
        let max_fetch = limit
            .saturating_mul(config.max_fetch_multiplier.max(1))
            .max(limit.saturating_add(100));
        Self {
            first_fetch: first_fetch.min(max_fetch),
            step: limit,
            max_rounds: config.refill_rounds.max(1),
            max_fetch,
        }
    }

    /// Number of candidates to request in a zero-based round.
    ///
    /// Values are monotonic and clamped to `max_fetch`; once the cap is
    /// reached consecutive rounds request the same count and the caller can
    /// stop because no new candidates will arrive.
    pub fn fetch_for_round(&self, round: usize) -> usize {
        self.first_fetch
            .saturating_add(self.step.saturating_mul(round))
            .min(self.max_fetch)
    }

    /// Maximum number of rounds, including the first.
    pub fn max_rounds(&self) -> usize {
        self.max_rounds
    }

    /// Hard ceiling on candidates requested in any single round.
    pub fn max_fetch(&self) -> usize {
        self.max_fetch
    }

    /// First-round candidate count.
    pub fn first_fetch(&self) -> usize {
        self.first_fetch
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> RecallConfig {
        RecallConfig::default()
    }

    #[test]
    fn no_post_filter_is_single_unamplified_round() {
        let budget = RecallBudget::new(50, false, &config());
        assert_eq!(budget.first_fetch(), 50);
        assert_eq!(budget.max_rounds(), 1);
        assert_eq!(budget.fetch_for_round(0), 50);
        assert_eq!(budget.max_fetch(), 50);
    }

    #[test]
    fn zero_limit_is_normalized_to_one() {
        let budget = RecallBudget::new(0, false, &config());
        assert_eq!(budget.first_fetch(), 1);
        assert_eq!(budget.fetch_for_round(0), 1);
    }

    #[test]
    fn post_filter_widens_first_round() {
        // factor 3 -> 50*3 = 150, above the limit+16 floor.
        let budget = RecallBudget::new(50, true, &config());
        assert_eq!(budget.first_fetch(), 150);
        assert_eq!(budget.max_rounds(), 3);
    }

    #[test]
    fn first_round_respects_floor_for_small_limits() {
        // factor 3 -> 2*3 = 6, below the limit+16 floor of 18.
        let budget = RecallBudget::new(2, true, &config());
        assert_eq!(budget.first_fetch(), 18);
    }

    #[test]
    fn later_rounds_append_step_and_clamp_to_ceiling() {
        let budget = RecallBudget::new(50, true, &config());
        assert_eq!(budget.fetch_for_round(0), 150);
        assert_eq!(budget.fetch_for_round(1), 200);
        assert_eq!(budget.fetch_for_round(2), 250);
        // max_fetch = max(50*10, 150) = 500.
        assert_eq!(budget.max_fetch(), 500);
        assert_eq!(budget.fetch_for_round(100), 500);
    }

    #[test]
    fn first_fetch_never_exceeds_ceiling() {
        let mut cfg = config();
        cfg.over_fetch_factor = 100;
        cfg.max_fetch_multiplier = 2;
        let budget = RecallBudget::new(50, true, &cfg);
        // max_fetch = max(50*2, 150) = 150; first_fetch clamped to it.
        assert_eq!(budget.max_fetch(), 150);
        assert_eq!(budget.first_fetch(), 150);
        assert_eq!(budget.fetch_for_round(5), 150);
    }

    #[test]
    fn degenerate_config_still_fetches_above_limit() {
        let mut cfg = config();
        cfg.over_fetch_factor = 0;
        cfg.max_fetch_multiplier = 0;
        cfg.refill_rounds = 0;
        let budget = RecallBudget::new(10, true, &cfg);
        // Factor clamps to 1, but the limit+16 floor still widens the first
        // round so post-filtered results can be backfilled.
        assert_eq!(budget.first_fetch(), 26);
        assert_eq!(budget.max_rounds(), 1);
        assert_eq!(budget.fetch_for_round(0), 26);
    }
}
