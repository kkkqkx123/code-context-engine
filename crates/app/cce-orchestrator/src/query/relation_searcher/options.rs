//! Relation query option builders.

use super::super::types::ExcludableContentType;

pub struct RelationQueryOptions {
    /// Maximum depth for traversal
    pub max_depth: usize,
    /// Pagination offset
    pub offset: usize,
    /// Pagination limit
    pub limit: usize,
    /// Include start node in results
    pub include_start: bool,
    /// Keep only entities whose file path is under this directory prefix
    pub directory_prefix: Option<String>,
    /// Content types to exclude (mirrors the main query path)
    pub exclude_content_types: Vec<ExcludableContentType>,
    /// Exact file paths to exclude (normalized project paths)
    pub excluded_files: Vec<String>,
    /// Keep only relations in these coarse domains
    /// (`call`, `dependency`, `structural`, `reference`, `template`, `other`).
    /// Empty means no domain filtering.
    pub relation_domains: Vec<String>,
    /// Whether to keep edges pointing outside the indexed project.
    pub include_external: bool,
}

impl Default for RelationQueryOptions {
    fn default() -> Self {
        Self {
            max_depth: 3,
            offset: 0,
            limit: 20,
            include_start: false,
            directory_prefix: None,
            exclude_content_types: Vec::new(),
            excluded_files: Vec::new(),
            relation_domains: Vec::new(),
            include_external: true,
        }
    }
}

impl RelationQueryOptions {
    /// Create new options with default values
    pub fn new() -> Self {
        Self::default()
    }

    /// Set maximum depth
    pub fn with_max_depth(mut self, max_depth: usize) -> Self {
        self.max_depth = max_depth;
        self
    }

    /// Set pagination offset
    pub fn with_offset(mut self, offset: usize) -> Self {
        self.offset = offset;
        self
    }

    /// Set pagination limit
    pub fn with_limit(mut self, limit: usize) -> Self {
        self.limit = limit;
        self
    }

    /// Set whether to include start node
    pub fn with_include_start(mut self, include_start: bool) -> Self {
        self.include_start = include_start;
        self
    }

    /// Set directory prefix filter
    pub fn with_directory_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.directory_prefix = Some(prefix.into());
        self
    }

    /// Exclude test files from results
    pub fn with_exclude_tests(mut self, exclude: bool) -> Self {
        if exclude
            && !self
                .exclude_content_types
                .contains(&ExcludableContentType::Test)
        {
            self.exclude_content_types.push(ExcludableContentType::Test);
        }
        self
    }

    /// Exclude generated outputs from results
    pub fn with_exclude_generated(mut self, exclude: bool) -> Self {
        if exclude
            && !self
                .exclude_content_types
                .contains(&ExcludableContentType::Generated)
        {
            self.exclude_content_types
                .push(ExcludableContentType::Generated);
        }
        self
    }

    /// Exclude third-party dependencies from results
    pub fn with_exclude_dependency(mut self, exclude: bool) -> Self {
        if exclude
            && !self
                .exclude_content_types
                .contains(&ExcludableContentType::Dependency)
        {
            self.exclude_content_types
                .push(ExcludableContentType::Dependency);
        }
        self
    }

    /// Set exact file paths to exclude
    pub fn with_excluded_files(mut self, files: Vec<String>) -> Self {
        self.excluded_files = files;
        self
    }

    /// Keep only relations in the given coarse domains.
    pub fn with_relation_domains(mut self, domains: Vec<String>) -> Self {
        self.relation_domains = domains;
        self
    }

    /// Set whether edges pointing outside the project are kept.
    pub fn with_include_external(mut self, include: bool) -> Self {
        self.include_external = include;
        self
    }
}

/// Path query options
#[derive(Debug, Clone)]
pub struct PathQueryOptions {
    /// Maximum depth for path search
    pub max_depth: usize,
    /// Maximum nodes to visit (safety limit)
    pub max_nodes: usize,
}

impl Default for PathQueryOptions {
    fn default() -> Self {
        Self {
            max_depth: 10,
            max_nodes: 10000,
        }
    }
}

impl PathQueryOptions {
    /// Create new options with default values
    pub fn new() -> Self {
        Self::default()
    }

    /// Set maximum depth
    pub fn with_max_depth(mut self, max_depth: usize) -> Self {
        self.max_depth = max_depth;
        self
    }

    /// Set maximum nodes
    pub fn with_max_nodes(mut self, max_nodes: usize) -> Self {
        self.max_nodes = max_nodes;
        self
    }
}
