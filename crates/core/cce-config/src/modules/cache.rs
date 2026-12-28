//! Unified cache configuration
//!
//! Consolidates cache capacities into a single top-level `[cache]` section.

use serde::{Deserialize, Serialize};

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
    /// Maximum number of files to cache chunk results
    pub max_entries: usize,
}

/// Query result cache configuration (moka)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct QueryResultCacheConfig {
    /// Maximum number of cached query results
    pub max_entries: u64,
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

impl Default for ChunkCacheConfig {
    fn default() -> Self {
        Self { max_entries: 100 }
    }
}

impl Default for QueryResultCacheConfig {
    fn default() -> Self {
        Self {
            max_entries: 1000,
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
        assert_eq!(config.query_result.max_entries, 1000);
        assert_eq!(config.query_embedding.max_entries, 512);
        assert_eq!(config.engine.max_projects, DEFAULT_ENGINE_MAX_PROJECTS);
    }
}
