//! Unified cache configuration
//!
//! Consolidates cache capacities into a single top-level `[cache]` section.

use serde::{Deserialize, Serialize};

use crate::validation::{Validate, ValidationResult};
use cce_types::error::config::ConfigValidationError;

/// Default maximum number of resident projects per component cache.
pub const DEFAULT_ENGINE_MAX_PROJECTS: usize = 16;

/// Number of resident materializations of a project's relation shard LRU:
/// the runtime copy and the base cache copy. Budget scaling and the memory
/// budget summary both account the shard LRU at this multiplicity.
pub const RELATION_SNAPSHOT_COPIES: u64 = 2;

/// Global cache configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobalCacheConfig {
    /// Master switch for derived caches
    pub enabled: bool,
    /// Chunk / file processing LRU cache
    pub chunk: ChunkCacheConfig,
    /// Query result cache (moka)
    pub query_result: QueryResultCacheConfig,
    /// Query embedding memoization cache (moka)
    pub query_embedding: QueryEmbeddingCacheConfig,
    /// Engine-level per-project component caches
    pub engine: EngineCacheConfig,
}

/// Chunk / file processing LRU cache configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ChunkCacheConfig {
    /// Maximum number of files to cache chunk results (0 disables)
    pub max_entries: usize,
    /// Maximum accounted bytes of cached chunk sets (0 = no byte limit)
    #[serde(default = "default_chunk_cache_max_bytes")]
    pub max_bytes: usize,
}

fn default_chunk_cache_max_bytes() -> usize {
    32 * 1024 * 1024
}

/// Query result cache configuration (moka)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct QueryResultCacheConfig {
    /// Maximum number of cached query results
    pub max_entries: u64,
    /// Maximum accounted bytes of cached query results (0 = no byte limit)
    #[serde(default = "default_query_result_max_bytes")]
    pub max_bytes: u64,
    /// Time-to-live for result cache in seconds
    pub ttl_secs: u64,
    /// Enable query result caching
    pub enabled: bool,
}

/// Query embedding memoization cache configuration (moka)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct QueryEmbeddingCacheConfig {
    /// Maximum number of cached query embeddings per searcher
    pub max_entries: u64,
    /// Maximum accounted bytes of cached query embeddings
    /// (0 = entry limit only). One entry costs its vector bytes plus a
    /// per-entry allowance, so high-dimensional models stay bounded in
    /// bytes as well as entries.
    #[serde(default = "default_query_embedding_max_bytes")]
    pub max_bytes: u64,
    /// Time-to-live for one cached query embedding in seconds
    pub ttl_secs: u64,
}

fn default_query_embedding_max_bytes() -> u64 {
    8 * 1024 * 1024
}

/// Engine-level per-project component cache configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineCacheConfig {
    /// Maximum number of projects whose components stay cached
    /// (0 = unlimited).
    #[serde(default = "default_engine_max_projects")]
    pub max_projects: usize,
    /// Total accounted bytes shared by every resident project's chunk
    /// cache, query result cache and relation shard LRU.
    /// 0 disables the total budget: each per-project byte budget then
    /// applies independently, so the resident sum scales with the
    /// number of cached projects. Defaults to a quarter of the effective
    /// memory limit (host `MemTotal` or container cgroup, whichever is
    /// smaller), capped at 2 GiB, and stays 0 where no limit can be read.
    #[serde(default = "default_engine_max_total_bytes")]
    pub max_total_bytes: u64,
}

impl EngineCacheConfig {
    /// Per-project share of the total byte budget. Zero means the total
    /// budget is disabled. An unlimited project count treats the total
    /// as a single-project share, which still bounds each project.
    pub fn per_project_share(&self) -> u64 {
        if self.max_total_bytes == 0 {
            0
        } else if self.max_projects == 0 {
            self.max_total_bytes
        } else {
            self.max_total_bytes / self.max_projects as u64
        }
    }

    /// Scale factor that brings one project's summed cache byte budgets
    /// within its total-budget share. Returns 1.0 when the budget is
    /// disabled or the sum already fits.
    pub fn scale_for_budget_sum(&self, summed_bytes: u64) -> f64 {
        let share = self.per_project_share();
        if share == 0 || summed_bytes == 0 || summed_bytes <= share {
            1.0
        } else {
            share as f64 / summed_bytes as f64
        }
    }

    /// Scale factor for one project's chunk cache, query result cache and
    /// relation shard LRU budgets. The relation shard budget counts at its
    /// two resident materializations so the scaling rule matches the memory
    /// budget summary accounting.
    pub fn scale_for_project_caches(
        &self,
        chunk_bytes: u64,
        query_result_bytes: u64,
        relation_shard_bytes: u64,
    ) -> f64 {
        let summed_bytes = chunk_bytes
            .saturating_add(query_result_bytes)
            .saturating_add(relation_shard_bytes.saturating_mul(RELATION_SNAPSHOT_COPIES));
        self.scale_for_budget_sum(summed_bytes)
    }
}

fn default_engine_max_projects() -> usize {
    DEFAULT_ENGINE_MAX_PROJECTS
}

fn default_engine_max_total_bytes() -> u64 {
    crate::memory_profile::MemoryProfile::detect().engine_cache_total_bytes()
}

/// Generous ceilings for the entry-count knobs: 0 keeps its documented
/// "unlimited" meaning, but a typo'd giant value is rejected at load time
/// instead of becoming an unbounded resident set at runtime.
const MAX_CACHE_ENTRIES_CEILING: u64 = 1_000_000;
const MAX_ENGINE_PROJECTS_CEILING: usize = 4096;
const MAX_ENGINE_TOTAL_BYTES_CEILING: u64 = 16 * 1024 * 1024 * 1024 * 1024;

impl Validate for GlobalCacheConfig {
    fn validate_structured(&self) -> ValidationResult {
        let mut errors = Vec::new();
        if self.query_result.max_entries > MAX_CACHE_ENTRIES_CEILING {
            errors.push(ConfigValidationError::out_of_range(
                "cache.query_result.max_entries",
                self.query_result.max_entries.to_string(),
                "0",
                MAX_CACHE_ENTRIES_CEILING.to_string(),
            ));
        }
        if self.query_embedding.max_bytes > MAX_ENGINE_TOTAL_BYTES_CEILING {
            errors.push(ConfigValidationError::out_of_range(
                "cache.query_embedding.max_bytes",
                self.query_embedding.max_bytes.to_string(),
                "0",
                MAX_ENGINE_TOTAL_BYTES_CEILING.to_string(),
            ));
        }
        if self.query_embedding.max_entries > MAX_CACHE_ENTRIES_CEILING {
            errors.push(ConfigValidationError::out_of_range(
                "cache.query_embedding.max_entries",
                self.query_embedding.max_entries.to_string(),
                "0",
                MAX_CACHE_ENTRIES_CEILING.to_string(),
            ));
        }
        if self.engine.max_total_bytes > MAX_ENGINE_TOTAL_BYTES_CEILING {
            errors.push(ConfigValidationError::out_of_range(
                "cache.engine.max_total_bytes",
                self.engine.max_total_bytes.to_string(),
                "0",
                MAX_ENGINE_TOTAL_BYTES_CEILING.to_string(),
            ));
        }
        if self.engine.max_projects > MAX_ENGINE_PROJECTS_CEILING {
            errors.push(ConfigValidationError::out_of_range(
                "cache.engine.max_projects",
                self.engine.max_projects.to_string(),
                "0",
                MAX_ENGINE_PROJECTS_CEILING.to_string(),
            ));
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(ConfigValidationError::multiple(errors))
        }
    }
}

impl Default for GlobalCacheConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            chunk: ChunkCacheConfig::default(),
            query_result: QueryResultCacheConfig::default(),
            query_embedding: QueryEmbeddingCacheConfig::default(),
            engine: EngineCacheConfig::default(),
        }
    }
}

fn default_query_result_max_bytes() -> u64 {
    64 * 1024 * 1024
}

impl Default for ChunkCacheConfig {
    fn default() -> Self {
        Self {
            max_entries: 100,
            max_bytes: default_chunk_cache_max_bytes(),
        }
    }
}

impl Default for QueryResultCacheConfig {
    fn default() -> Self {
        Self {
            max_entries: 1000,
            max_bytes: default_query_result_max_bytes(),
            ttl_secs: 300,
            enabled: true,
        }
    }
}

impl Default for QueryEmbeddingCacheConfig {
    fn default() -> Self {
        Self {
            max_entries: 512,
            max_bytes: default_query_embedding_max_bytes(),
            ttl_secs: 600,
        }
    }
}

impl Default for EngineCacheConfig {
    fn default() -> Self {
        Self {
            max_projects: default_engine_max_projects(),
            max_total_bytes: default_engine_max_total_bytes(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_bounded() {
        let config = GlobalCacheConfig::default();
        assert!(config.enabled);
        assert_eq!(config.chunk.max_entries, 100);
        assert_eq!(config.chunk.max_bytes, 32 * 1024 * 1024);
        assert_eq!(config.query_result.max_entries, 1000);
        assert_eq!(config.query_result.max_bytes, 64 * 1024 * 1024);
        assert_eq!(config.query_embedding.max_entries, 512);
        assert_eq!(config.query_embedding.max_bytes, 8 * 1024 * 1024);
        assert_eq!(config.engine.max_projects, DEFAULT_ENGINE_MAX_PROJECTS);
        assert_eq!(
            config.engine.max_total_bytes,
            default_engine_max_total_bytes(),
            "default total budget must derive from the effective memory limit"
        );
        assert!(
            config.engine.max_total_bytes <= 2 * 1024 * 1024 * 1024,
            "default total budget must stay capped at 2 GiB"
        );
    }

    #[test]
    fn total_budget_scales_per_project_sums_to_the_share() {
        let engine = EngineCacheConfig {
            max_projects: 4,
            max_total_bytes: 128 * 1024 * 1024,
        };
        assert_eq!(engine.per_project_share(), 32 * 1024 * 1024);
        // A sum within the share is untouched; a sum at twice the share
        // scales by one half.
        assert_eq!(engine.scale_for_budget_sum(16 * 1024 * 1024), 1.0);
        assert_eq!(engine.scale_for_budget_sum(64 * 1024 * 1024), 0.5);
        // Disabled budget never scales.
        let disabled = EngineCacheConfig {
            max_projects: 4,
            max_total_bytes: 0,
        };
        assert_eq!(disabled.per_project_share(), 0);
        assert_eq!(disabled.scale_for_budget_sum(u64::MAX), 1.0);
        // Unlimited project count uses the total as the single share.
        let unlimited_projects = EngineCacheConfig {
            max_projects: 0,
            max_total_bytes: 1024,
        };
        assert_eq!(unlimited_projects.per_project_share(), 1024);
    }

    #[test]
    fn project_cache_scaling_counts_relation_shard_twice() {
        let engine = EngineCacheConfig {
            max_projects: 2,
            max_total_bytes: 60 * 1024 * 1024,
        };
        // Raw one-copy sum is 20 + 40 + 40 = 100 MiB, weighted is 140 MiB;
        // the share is 30 MiB, so the scale must use the weighted sum.
        let scale =
            engine.scale_for_project_caches(20 * 1024 * 1024, 40 * 1024 * 1024, 40 * 1024 * 1024);
        assert!((scale - 30.0 / 140.0).abs() < 1e-9);
        // Zero relation shard leaves the plain sum unchanged.
        let plain = engine.scale_for_project_caches(20 * 1024 * 1024, 40 * 1024 * 1024, 0);
        assert!((plain - 0.5).abs() < 1e-9);
    }
}
