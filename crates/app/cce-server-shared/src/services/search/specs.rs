//! Neutral search specs.

use cce_api::models::{QueryStageTimingsDto, SearchResultItem, SubQueryStatDto};
use cce_orchestrator::query::QueryIntent;
use cce_orchestrator::query::types::{ExcludableContentType, SearchSources};
use cce_types::FileCategory;

use crate::engine::EngineError;

#[derive(Debug, thiserror::Error)]
pub enum SearchServiceError {
    /// A wire value failed to parse (query type, category, intent, ...).
    #[error("invalid query: {0}")]
    InvalidInput(String),
    /// A malformed query request (empty text or missing sub-queries).
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    /// Project selector failed validation or lookup.
    #[error("{message}")]
    ProjectRequest {
        /// Wire error code chosen from the project service error.
        code: &'static str,
        /// Human-readable failure description.
        message: String,
    },
    /// The project entry could not be loaded.
    #[error("failed to load project config: {0}")]
    Project(String),
    /// Searcher construction or query execution failed.
    #[error("{0}")]
    Execution(String),
}

impl From<EngineError> for SearchServiceError {
    fn from(error: EngineError) -> Self {
        Self::Execution(error.to_string())
    }
}

impl SearchServiceError {
    /// Stable wire error code shared by the HTTP and MCP surfaces.
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::InvalidInput(_) => cce_types::error_codes::INVALID_INPUT,
            Self::InvalidRequest(_) => cce_types::error_codes::INVALID_REQUEST,
            Self::ProjectRequest { code, .. } => code,
            Self::Project(_) => cce_types::error_codes::SERVICE_UNAVAILABLE,
            Self::Execution(_) => cce_types::error_codes::QUERY_ERROR,
        }
    }
}

/// Filter and tuning knobs shared by single and aggregated queries.
#[derive(Debug, Clone, Default)]
pub struct SharedQueryFields {
    /// Maximum number of results; `None` keeps the project default.
    pub limit: Option<usize>,
    /// Minimum unified score; `None` keeps the project default.
    pub min_score: Option<f32>,
    /// Rerank master switch override; `None` keeps the project default.
    pub enable_rerank: Option<bool>,
    /// Rerank candidate budget override; `None` keeps the project default.
    pub rerank_max_candidates: Option<usize>,
    /// Directory prefix filter.
    pub directory_prefix: Option<String>,
    /// Already-parsed excluded content types.
    pub exclude_content_types: Vec<ExcludableContentType>,
    /// Already-parsed included file categories.
    pub include_categories: Vec<FileCategory>,
    /// Already-parsed excluded file categories.
    pub exclude_categories: Vec<FileCategory>,
    /// Glob exclude patterns.
    pub exclude_patterns: Vec<String>,
    /// Glob include patterns.
    pub include_patterns: Vec<String>,
    /// Already-parsed query intent; `None` means auto-detect.
    pub query_intent: Option<QueryIntent>,
    /// Relation-expansion opt-in for the final hits.
    pub expand: bool,
}

/// One single-query request described without transport types.
#[derive(Debug, Clone)]
pub struct SingleQuerySpec {
    /// Query text.
    pub query: String,
    /// Retrieval sources.
    pub sources: SearchSources,
    /// Shared knobs.
    pub fields: SharedQueryFields,
}

/// One aggregated sub-query described without transport types.
#[derive(Debug, Clone)]
pub struct SubQuerySpec {
    /// Sub-query text.
    pub text: String,
    /// Retrieval sources.
    pub sources: SearchSources,
    /// Score scale applied before the cross-query merge.
    pub weight: f32,
}

/// One aggregated-query request described without transport types.
#[derive(Debug, Clone)]
pub struct AggregatedQuerySpec {
    /// Original user question the sub-queries were derived from, if the caller
    /// supplied one.
    pub query: Option<String>,
    /// Sub-queries to run in parallel and merge.
    pub sub_queries: Vec<SubQuerySpec>,
    /// Shared knobs.
    pub fields: SharedQueryFields,
}

/// One file-search request described without transport types.
#[derive(Debug, Clone)]
pub struct FileSearchSpec {
    /// Fuzzy filename query.
    pub query: String,
    /// Maximum number of hits.
    pub limit: usize,
    /// When true return size and line counts, otherwise paths only.
    pub detail: bool,
    /// Directory prefix filter, shared with the query paths.
    pub directory_prefix: Option<String>,
    /// Already-parsed excluded content types.
    pub exclude_content_types: Vec<ExcludableContentType>,
    /// Glob include patterns.
    pub include_patterns: Vec<String>,
    /// Glob exclude patterns.
    pub exclude_patterns: Vec<String>,
}

/// One file hit converted for transport rendering.
#[derive(Debug, Clone)]
pub struct FileSearchItem {
    /// Project-relative path with `/` separators.
    pub path: String,
    /// File size in bytes, present only for the detailed tier.
    pub size_bytes: Option<u64>,
    /// Newline-terminated line count, present only for the detailed tier.
    pub line_count: Option<u64>,
}

/// Converted file-search outcome ready for transport rendering.
#[derive(Debug)]
pub struct FileSearchOutcome {
    /// Number of hits returned.
    pub total: usize,
    /// Ordered hits, best match first.
    pub items: Vec<FileSearchItem>,
}

/// Converted search outcome ready for transport rendering.
#[derive(Debug)]
pub struct SearchOutcome {
    /// Total hits before limiting.
    pub total: usize,
    /// Converted API items.
    pub items: Vec<SearchResultItem>,
    /// Engine-side execution time in milliseconds.
    pub elapsed_ms: u64,
    /// Retrieval sources that contributed.
    pub sources: Vec<String>,
    /// Sub-query texts that failed during aggregated search.
    pub failed_sub_queries: Vec<String>,
    /// Number of sub-queries supplied by the caller.
    pub planned_sub_queries: usize,
    /// Number of sub-queries that entered the retrieval pipeline.
    pub executed_sub_queries: usize,
    /// Number of sub-queries whose candidates contributed to the result.
    pub succeeded_sub_queries: usize,
    /// Number of sub-queries served by their own cached results.
    pub sub_query_cache_hits: usize,
    /// Whether the engine served the aggregate result from cache.
    pub from_cache: bool,
    /// Relation snapshot epoch, when available.
    pub relation_epoch: Option<i64>,
    /// Whether the relation snapshot is stale.
    pub relation_stale: bool,
    /// Per-sub-query accounting in caller order (empty for single queries).
    pub sub_query_stats: Vec<SubQueryStatDto>,
    /// Per-call stage accounting.
    pub stages: QueryStageTimingsDto,
}
