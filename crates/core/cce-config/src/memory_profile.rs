//! Memory defaults derived from the effective memory limit.
//!
//! Every anonymous-memory threshold and default component budget derives
//! from a single source: the effective memory limit (host total or container
//! cgroup limit, whichever is smaller). A missing or zero limit disables
//! every derivation, keeping the zero-means-disabled contract of the
//! configuration fields.

const GIB: u64 = 1024 * 1024 * 1024;
const KIB: u64 = 1024;

/// Effective memory limit and the defaults derived from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MemoryProfile {
    limit_bytes: Option<u64>,
}

impl MemoryProfile {
    /// Build a profile from an already-resolved limit.
    pub fn from_limit(limit_bytes: Option<u64>) -> Self {
        Self {
            limit_bytes: limit_bytes.filter(|&bytes| bytes > 0),
        }
    }

    /// Probe the effective memory limit of this process.
    pub fn detect() -> Self {
        Self::from_limit(cce_utils::memory_limit_bytes())
    }

    /// Effective limit in bytes when detectable.
    pub fn limit_bytes(&self) -> Option<u64> {
        self.limit_bytes
    }

    fn fraction(&self, divisor: u64, cap_bytes: u64) -> Option<u64> {
        self.limit_bytes
            .map(|limit| (limit / divisor).min(cap_bytes))
    }

    /// Anonymous (heap) resident threshold in KiB for conditional batch-gap
    /// allocator trim: a quarter of the effective limit, capped at 2 GiB.
    pub fn arena_trim_rss_threshold_kb(&self) -> u64 {
        self.fraction(4, 2 * GIB)
            .map(|bytes| bytes / KIB)
            .unwrap_or(0)
    }

    /// Anonymous (heap) resident ceiling in KiB for the batch-gap governor:
    /// half of the effective limit, capped at 8 GiB.
    pub fn rss_ceiling_kb(&self) -> u64 {
        self.fraction(2, 8 * GIB)
            .map(|bytes| bytes / KIB)
            .unwrap_or(0)
    }

    /// Total byte budget shared by every cached project's caches: a quarter
    /// of the effective limit, capped at 2 GiB.
    pub fn engine_cache_total_bytes(&self) -> u64 {
        self.fraction(4, 2 * GIB).unwrap_or(0)
    }

    /// Default per-collection byte budget for the local vector engine: a
    /// quarter of the effective limit, capped at 4 GiB.
    pub fn local_vector_budget_bytes(&self) -> u64 {
        self.fraction(4, 4 * GIB).unwrap_or(0)
    }

    /// Default transient build-memory budget for the local vector engine:
    /// an eighth of the effective limit, capped at 2 GiB.
    pub fn local_vector_build_budget_bytes(&self) -> u64 {
        self.fraction(8, 2 * GIB).unwrap_or(0)
    }

    /// Per-collection budget used by the low-memory preset: an eighth of
    /// the effective limit, capped at 1 GiB.
    pub fn low_memory_vector_budget_bytes(&self) -> u64 {
        self.fraction(8, GIB).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_limit_disables_every_derivation() {
        for profile in [
            MemoryProfile::from_limit(None),
            MemoryProfile::from_limit(Some(0)),
        ] {
            assert_eq!(profile.limit_bytes(), None);
            assert_eq!(profile.arena_trim_rss_threshold_kb(), 0);
            assert_eq!(profile.rss_ceiling_kb(), 0);
            assert_eq!(profile.engine_cache_total_bytes(), 0);
            assert_eq!(profile.local_vector_budget_bytes(), 0);
            assert_eq!(profile.local_vector_build_budget_bytes(), 0);
            assert_eq!(profile.low_memory_vector_budget_bytes(), 0);
        }
    }

    #[test]
    fn eight_gib_limit_scales_linearly() {
        let profile = MemoryProfile::from_limit(Some(8 * GIB));
        assert_eq!(profile.limit_bytes(), Some(8 * GIB));
        assert_eq!(profile.arena_trim_rss_threshold_kb(), 2 * GIB / KIB);
        assert_eq!(profile.rss_ceiling_kb(), 4 * GIB / KIB);
        assert_eq!(profile.engine_cache_total_bytes(), 2 * GIB);
        assert_eq!(profile.local_vector_budget_bytes(), 2 * GIB);
        assert_eq!(profile.local_vector_build_budget_bytes(), GIB);
        assert_eq!(profile.low_memory_vector_budget_bytes(), GIB);
    }

    #[test]
    fn large_limit_hits_every_cap() {
        let profile = MemoryProfile::from_limit(Some(128 * GIB));
        assert_eq!(profile.arena_trim_rss_threshold_kb(), 2 * GIB / KIB);
        assert_eq!(profile.rss_ceiling_kb(), 8 * GIB / KIB);
        assert_eq!(profile.engine_cache_total_bytes(), 2 * GIB);
        assert_eq!(profile.local_vector_budget_bytes(), 4 * GIB);
        assert_eq!(profile.local_vector_build_budget_bytes(), 2 * GIB);
        assert_eq!(profile.low_memory_vector_budget_bytes(), GIB);
    }

    #[test]
    fn small_limit_stays_below_caps() {
        let profile = MemoryProfile::from_limit(Some(GIB));
        assert_eq!(profile.arena_trim_rss_threshold_kb(), GIB / 4 / KIB);
        assert_eq!(profile.rss_ceiling_kb(), GIB / 2 / KIB);
        assert_eq!(profile.engine_cache_total_bytes(), GIB / 4);
        assert_eq!(profile.local_vector_budget_bytes(), GIB / 4);
        assert_eq!(profile.local_vector_build_budget_bytes(), GIB / 8);
        assert_eq!(profile.low_memory_vector_budget_bytes(), GIB / 8);
    }
}
