//! File and relation filters.

use super::options::*;
use cce_types::ResolvedRelation;
use std::collections::HashSet;

use super::super::types::ExcludableContentType;

/// File-level post-filter derived from `RelationQueryOptions`.
///
/// The relation snapshot is a pure in-memory index (no storage-layer filter
/// pushdown like Qdrant/tantivy), so filtering is applied on query output
/// and direct-neighbor results. Content-type exclusion reuses the shared
/// path classification (`path_excluded_by_types`), identical to the main
/// query path and the expansion path filter.
#[derive(Debug, Default, Clone)]
pub(crate) struct FileRecordFilter {
    pub(crate) directory_prefix: Option<String>,
    pub(crate) excluded_types: Vec<ExcludableContentType>,
    pub(crate) excluded_files: HashSet<String>,
    pub(crate) relation_domains: HashSet<String>,
    pub(crate) include_external: bool,
}

impl FileRecordFilter {
    /// Deterministic fingerprint for cache keys covering all filter state.
    pub(crate) fn fingerprint(options: &RelationQueryOptions) -> String {
        let mut domains: Vec<&str> = options
            .relation_domains
            .iter()
            .map(|s| s.as_str())
            .collect();
        domains.sort_unstable();
        let mut excluded: Vec<&str> = options.excluded_files.iter().map(|s| s.as_str()).collect();
        excluded.sort_unstable();
        let mut content_types: Vec<String> = options
            .exclude_content_types
            .iter()
            .map(|c| format!("{c:?}"))
            .collect();
        content_types.sort();
        format!(
            "dir={:?}|tests={}|excl={:?}|domains={:?}|ext={}",
            options.directory_prefix,
            content_types.join(","),
            excluded,
            domains,
            options.include_external
        )
    }

    pub(crate) fn from_options(options: &RelationQueryOptions) -> Self {
        Self {
            directory_prefix: options
                .directory_prefix
                .as_deref()
                .map(|p| cce_types::normalize_project_path(p.trim_matches('/'))),
            excluded_types: options.exclude_content_types.clone(),
            excluded_files: options
                .excluded_files
                .iter()
                .map(|f| cce_types::normalize_project_path(f))
                .collect(),
            relation_domains: options.relation_domains.iter().cloned().collect(),
            include_external: options.include_external,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.directory_prefix.is_none()
            && self.excluded_types.is_empty()
            && self.excluded_files.is_empty()
            && self.relation_domains.is_empty()
            && self.include_external
    }

    pub(crate) fn matches_relation(&self, relation: &ResolvedRelation) -> bool {
        if !self.include_external && relation.is_external {
            return false;
        }
        if self.relation_domains.is_empty() {
            return true;
        }
        self.relation_domains
            .contains(relation.relation_type.domain())
    }

    /// Whether a file path passes the filter. An unknown path is only kept
    /// when no directory constraint is active, so a scoped query never
    /// reports nodes it cannot place.
    pub(crate) fn matches_path(&self, path: Option<&str>) -> bool {
        let Some(path) = path else {
            return self.directory_prefix.is_none();
        };
        let normalized = cce_types::normalize_project_path(path);
        if let Some(prefix) = &self.directory_prefix {
            let inside = normalized == *prefix || normalized.starts_with(&format!("{prefix}/"));
            if !inside {
                return false;
            }
        }
        if !self.excluded_types.is_empty()
            && crate::query::types::query_options::path_excluded_by_types(
                &normalized,
                &self.excluded_types,
            )
        {
            return false;
        }
        if self.excluded_files.contains(&normalized) {
            return false;
        }
        true
    }
}
