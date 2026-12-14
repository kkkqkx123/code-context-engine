//! Query coordinator for unified query interface
//!
//! Provides a single entry point for all query operations,
//! coordinating between different search strategies.
//!
//! # Design Note
//!
//! This coordinator serves as a unified facade that:
//! - Provides a single entry point for all query operations
//! - Hides internal implementation details from callers
//! - Enables future cross-searcher coordination without API changes
//!
//! While current methods delegate to internal searchers, this design
//! allows for future enhancements like:
//! - Cross-searcher result fusion
//! - Query planning and optimization
//! - Caching at the coordinator level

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
mod aggregated;
mod core;
mod files;
mod relation_delegate;
mod retry;
mod scores;
mod search;
mod view;

#[cfg(test)]
mod tests;

pub use core::{QueryCoordinator, QueryCoordinatorBuilder};
pub use scores::combine_aggregate_scores;
