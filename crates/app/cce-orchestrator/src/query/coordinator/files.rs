//! File search and capabilities.

use super::super::error::{QueryError, Result};
use super::super::types::QueryOptions;
use crate::query::coordinator::QueryCoordinator;

impl QueryCoordinator {
    /// Check if required capabilities are available for the query
    pub(crate) fn check_capabilities(&self, options: &QueryOptions) -> Result<()> {
        // Check vector capability
        if options.sources.vector && !self.capabilities.has_vectors() {
            return Err(QueryError::index_not_available("vector"));
        }

        // Check BM25 capability
        if options.sources.bm25 && !self.capabilities.has_bm25() {
            return Err(QueryError::index_not_available("bm25"));
        }

        Ok(())
    }

    /// Invalidate all caches
    pub async fn invalidate_cache(&self) {
        self.cache.invalidate_all().await;
    }

    // ========== File Search ==========
    // Fuzzy path matching over project files, independent of every index.
    // The local branch walks the project directory directly and observes the
    // latest filesystem state; caller-supplied path filters apply through
    // the shared path filter. Branches without live project files rank the
    // indexed file rows of the active epoch view with the same matcher and
    // ordering instead, returning path-only hits without live metadata.

    /// Search file paths matching `query`, returning at most `limit` paths.
    ///
    /// Paths are project-relative and ordered by match quality with a lexical
    /// tiebreak. No index capability is required: files exist regardless of
    /// which indexes are enabled.
    pub async fn search_file_paths(
        &self,
        query: &str,
        limit: usize,
        options: &super::super::files::FileSearchOptions,
    ) -> Result<Vec<String>> {
        let hits = self.search_files(query, limit, options).await?;
        Ok(hits.into_iter().map(|hit| hit.path).collect())
    }

    /// Search files matching `query`, attaching size and line count.
    ///
    /// Shares the matcher and ordering with [`Self::search_file_paths`];
    /// files unreadable at stat time are skipped. The embedded store always
    /// keeps live project files, so search walks the project directory.
    pub async fn search_files(
        &self,
        query: &str,
        limit: usize,
        options: &super::super::files::FileSearchOptions,
    ) -> Result<Vec<super::super::files::FileHit>> {
        self.metadata_store.as_ref().ok_or_else(|| {
            QueryError::config("file search requires a relation store for project lookup")
        })?;
        let root = self.resolve_file_search_root().await?;
        let query = query.to_string();
        let options = options.clone();
        tokio::task::spawn_blocking(move || {
            super::super::files::search_files(&root, &query, limit, &options)
        })
        .await
        .map_err(|e| QueryError::storage(&format!("File search task failed: {e}")))?
    }

    /// Resolve the project directory file search walks.
    pub(crate) async fn resolve_file_search_root(&self) -> Result<std::path::PathBuf> {
        use cce_storage_common::MetadataStorage;
        let store = self.metadata_store.as_ref().ok_or_else(|| {
            QueryError::config("file search requires a relation store for project lookup")
        })?;
        let record = store
            .project_record(self.project_id)
            .await
            .map_err(|e| QueryError::storage(&format!("Failed to resolve project root: {e}")))?
            .ok_or_else(|| {
                QueryError::not_found(format!("Project {} not found", self.project_id))
            })?;
        Ok(std::path::PathBuf::from(record.root_path))
    }

    // ========== Relation Queries ==========
    // These methods delegate to RelationSearcher for consistent behavior
}
