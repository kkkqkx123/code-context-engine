//! Hybrid retrieval fusion module
//!
//! Combines results from two independent recall paths (vector + BM25) at the
//! alignment-key level (entity id, else segment id, else chunk id). The
//! [`RecallFusionAlgorithm`](cce_config::modules::search::RecallFusionAlgorithm)
//! selected in `[search.fusion]` decides how per-key scores combine:
//! normalized weighted sum (default), reciprocal rank fusion, or
//! weight-aware Borda count.
//!
//! Per-query-intent weight profiles and plugin weight overrides only swap
//! the weight pair; they never change the algorithm implicitly.

mod aligner;
mod merger;
mod normalizer;

pub use aligner::{
    FusionAlignmentStats, KeyCompletionOutcome, alignment_key, complete_keys_from_records,
    compute_alignment_coverage, expand_multi_entity_results, is_alignable, unified_dedup_key,
    weak_post_key,
};
pub use merger::{fuse_hybrid_results, fuse_hybrid_results_with_stats};
pub use normalizer::{NormalizedPath, minmax_normalize};

pub use cce_config::modules::search::HybridFusionConfig;

#[cfg(test)]
mod tests;
