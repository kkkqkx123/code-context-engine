//! Expansion path filter.

#[derive(Clone, Debug, Default)]
pub struct ExpansionPathFilter {
    pub directory_prefix: Option<String>,
    pub exclude_content_types: Vec<crate::query::types::ExcludableContentType>,
    pub include_categories: Vec<cce_types::FileCategory>,
    pub exclude_categories: Vec<cce_types::FileCategory>,
    pub include_patterns: Vec<String>,
    pub exclude_patterns: Vec<String>,
}

impl ExpansionPathFilter {
    pub fn allows(&self, file_path: &str) -> bool {
        let normalized = cce_types::normalize_project_path(file_path);
        if let Some(prefix) = &self.directory_prefix {
            let p = cce_types::normalize_project_path(prefix.trim_matches('/'));
            if !(normalized == p || normalized.starts_with(&format!("{p}/"))) {
                return false;
            }
        }
        if crate::query::types::query_options::path_excluded_by_types(
            &normalized,
            &self.exclude_content_types,
        ) {
            return false;
        }
        if !self.include_categories.is_empty() || !self.exclude_categories.is_empty() {
            let category = cce_types::FileCategory::determine_from_path(&normalized);
            if !self.include_categories.is_empty() && !self.include_categories.contains(&category) {
                return false;
            }
            if self.exclude_categories.contains(&category) {
                return false;
            }
        }
        if !self.include_patterns.is_empty() || !self.exclude_patterns.is_empty() {
            let filter = crate::query::retrieval::primitives::GlobFilter::new();
            let probe = crate::query::types::SearchResult {
                file_path: normalized.clone(),
                ..Default::default()
            };
            let kept = filter
                .apply(vec![probe], &self.include_patterns, &self.exclude_patterns)
                .unwrap_or_default();
            if kept.is_empty() {
                return false;
            }
        }
        true
    }
}
