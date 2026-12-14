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
            cache: Arc::new(RwLock::new(QueryCache::new(128))),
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
