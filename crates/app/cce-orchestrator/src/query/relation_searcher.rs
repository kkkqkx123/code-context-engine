//! Relation searcher for call chain and inheritance queries
//!
//! Provides a unified interface for relation queries with pagination
//! and error handling.

use cce_codegraph::CallChainQuery;
use cce_codegraph::query::QueryCache;
use parking_lot::RwLock;
use std::sync::Arc;

mod analysis;
mod calls;
mod filter;
mod hierarchy;
mod options;
mod structural;

#[cfg(test)]
mod tests;

pub use hierarchy::{InheritanceTree, InterfaceHierarchy, ModuleRelations};
pub use options::{PathQueryOptions, RelationQueryOptions};
pub use structural::{StructuralDirection, StructuralKind, StructuralRelation};

/// Entry capacity of each relation-layer query LRU (references,
/// call-chains, callers). Deliberately small and fixed: this cache lives
/// in the parser layer and holds edge vectors, unlike the index-side
/// query-result cache governed by `[cache.query_result]`; wiring the
/// global entry count here would multiply it across three tables.
const RELATION_QUERY_CACHE_CAPACITY: usize = 128;

#[derive(Clone)]
pub struct RelationSearcher {
    query: Arc<CallChainQuery>,
    cache: Arc<RwLock<QueryCache>>,
}

impl RelationSearcher {
    /// Create a new relation searcher
    pub fn new(query: Arc<CallChainQuery>) -> Self {
        Self {
            query,
            cache: Arc::new(RwLock::new(QueryCache::new(RELATION_QUERY_CACHE_CAPACITY))),
        }
    }

    /// Create from an existing query
    pub fn from_query(query: CallChainQuery) -> Self {
        Self::new(Arc::new(query))
    }

    /// Get a reference to the underlying query
    pub fn query(&self) -> &CallChainQuery {
        &self.query
    }

    /// Access the query cache
    pub fn cache(&self) -> &RwLock<QueryCache> {
        &self.cache
    }
}
