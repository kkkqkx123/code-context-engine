//! Unified cache configuration
//!
//! Consolidates cache capacities into a single top-level `[cache]` section.

use serde::{Deserialize, Serialize};

use crate::validation::{Validate, ValidationResult};
use cce_types::error::config::ConfigValidationError;

/// Default maximum number of resident projects per component cache.
pub const DEFAULT_ENGINE_MAX_PROJECTS: usize = 16;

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
    /// Time-to-live for one cached query embedding in seconds
    pub ttl_secs: u64,
}

/// Engine-level per-project component cache configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineCacheConfig {
    /// Maximum number of projects whose components stay cached
    /// (0 = unlimited).
    #[serde(default = "default_engine_max_projects")]
    pub max_projects: usize,
}

fn default_engine_max_projects() -> usize {
    DEFAULT_ENGINE_MAX_PROJECTS
}

/// Generous ceilings for the entry-count knobs: 0 keeps its documented
/// "unlimited" meaning, but a typo'd giant value is rejected at load time
/// instead of becoming an unbounded resident set at runtime.
const MAX_CACHE_ENTRIES_CEILING: u64 = 1_000_000;
const MAX_ENGINE_PROJECTS_CEILING: usize = 4096;

impl Validate for GlobalCacheConfig {
    fn validate_structured(&self) -> ValidationResult {
        let mut errors = Vec::new();
        if self.query_result.max_entries > MAX_CACHE_ENTRIES_CEILING {
            errors.push(ConfigValidationError::out_of_range(
                "cache.query_result.max_entries",
                self.query_result.max_entries.to_string(),
                "0",
                &MAX_CACHE_ENTRIES_CEILING.to_string(),
            ));
        }
        if self.query_embedding.max_entries > MAX_CACHE_ENTRIES_CEILING {
            errors.push(ConfigValidationError::out_of_range(
                "cache.query_embedding.max_entries",
                self.query_embedding.max_entries.to_string(),
                "0",
                &MAX_CACHE_ENTRIES_CEILING.to_string(),
            ));
        }
        if self.engine.max_projects > MAX_ENGINE_PROJECTS_CEILING {
            errors.push(ConfigValidationError::out_of_range(
                "cache.engine.max_projects",
                self.engine.max_projects.to_string(),
                "0",
                &MAX_ENGINE_PROJECTS_CEILING.to_string(),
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
            ttl_secs: 600,
        }
    }
}

impl Default for EngineCacheConfig {
    fn default() -> Self {
        Self {
            max_projects: default_engine_max_projects(),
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
        assert_eq!(config.engine.max_projects, DEFAULT_ENGINE_MAX_PROJECTS);
    }
}
