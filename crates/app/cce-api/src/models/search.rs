//! Search models

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::response::{DEFAULT_SEARCH_LIMIT, PageMeta};

/// Retrieval channel of a search request. Selects which recall paths run;
/// intent-based fusion weighting is decided server-side from the query.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SearchChannel {
    /// Dense vector recall only.
    Vector,
    /// BM25 recall only.
    Bm25,
    /// Vector and BM25 recall with fusion.
    #[default]
    Hybrid,
}

impl SearchChannel {
    /// Parse a wire label, case-insensitively.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "vector" => Some(Self::Vector),
            "bm25" => Some(Self::Bm25),
            "hybrid" => Some(Self::Hybrid),
            _ => None,
        }
    }

    /// Stable wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Vector => "vector",
            Self::Bm25 => "bm25",
            Self::Hybrid => "hybrid",
        }
    }
}

impl std::fmt::Display for SearchChannel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Search request
#[derive(Debug, Serialize, Deserialize, Default, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchRequest {
    /// Project ID owning the index to search (must be positive). Resolving
    /// a project root path to an id is the caller's local step before
    /// issuing the request.
    pub project_id: i64,
    pub query: String,
    #[serde(default)]
    pub query_type: SearchChannel,
    #[serde(default = "default_limit")]
    pub limit: usize,
    #[serde(default)]
    pub min_score: Option<f32>,
    /// Path filter
    #[serde(default)]
    pub directory_prefix: Option<String>,
    #[serde(default)]
    pub exclude_patterns: Vec<String>,
    #[serde(default)]
    pub include_patterns: Vec<String>,
    /// Content types to exclude (canonical values: "test", "generated", "dependency")
    #[serde(default)]
    pub exclude_content_types: Vec<String>,
    /// Include only specific category values (e.g., ["code", "config"])
    #[serde(default)]
    pub include_categories: Vec<String>,
    /// Exclude specific category values (e.g., ["code", "config"])
    #[serde(default)]
    pub exclude_categories: Vec<String>,
    /// Per-request rerank override
    #[serde(default)]
    pub enable_rerank: Option<bool>,
    /// Per-request rerank max candidates override
    #[serde(default)]
    pub rerank_max_candidates: Option<usize>,
    /// Per-request relation-expansion opt-in. When `Some(true)` the server
    /// resolves call-graph neighbours for the top-N hits and annotates them
    /// into `code_chunk`; `None` defers to the project configuration.
    #[serde(default)]
    pub expand: Option<bool>,
}

/// Search response shared by single and aggregated search endpoints
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct SearchResponse {
    /// Fusion and limiting produce no pre-pagination total, so `total` is
    /// null; `returned` counts the items in this response.
    #[serde(flatten)]
    pub page: PageMeta,
    pub items: Vec<SearchResultItem>,
    pub elapsed_ms: u64,
    #[serde(default)]
    pub sources_used: Vec<String>,
    /// Sub-query texts that failed during an aggregated search (empty for
    /// single queries); makes partial degradation visible to the caller.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_sub_queries: Vec<String>,
    /// Number of sub-queries supplied by the caller.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub planned_sub_queries: usize,
    /// Number of sub-queries that entered the retrieval pipeline. Zero when
    /// the whole aggregate result was served from the result cache.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub executed_sub_queries: usize,
    /// Number of sub-queries whose candidate lists contributed to this result.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub succeeded_sub_queries: usize,
    /// Number of executed sub-queries served by their own cached results.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub sub_query_cache_hits: usize,
    /// Whether the aggregate result was served from the shared result cache.
    #[serde(default)]
    pub from_cache: bool,
    /// Relation snapshot version the query ran against, when a snapshot is
    /// available. Lets callers judge result freshness against graph query
    /// versions. Absent when no snapshot could be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relation: Option<SearchRelationStamp>,
    /// Per-sub-query accounting in caller order (empty for single queries and
    /// for a fully cached aggregate answer, where nothing ran).
    ///
    /// `failed_sub_queries` says a sub-query did not contribute; this says
    /// whether it erred, timed out or simply matched nothing, and how much of
    /// what it recalled survived the merge.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sub_query_stats: Vec<SubQueryStatDto>,
}

/// Relation snapshot version stamp of a search response.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
pub struct SearchRelationStamp {
    /// Relation epoch the backing index was at when the query ran.
    pub relation_epoch: i64,
    /// True when the serving relation snapshot reports itself stale.
    pub relation_stale: bool,
}

/// Terminal state of one sub-query inside an aggregated request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SubQueryStatusDto {
    /// Recalled a non-empty candidate list.
    Succeeded,
    /// Ran to completion and recalled nothing.
    Empty,
    /// Failed before producing a candidate list.
    Failed,
    /// Cut off by the aggregate request's sub-query deadline.
    TimedOut,
}

impl SubQueryStatusDto {
    /// Stable wire label.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::Empty => "empty",
            Self::Failed => "failed",
            Self::TimedOut => "timed_out",
        }
    }
}

/// Per-sub-query execution accounting for aggregated search.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SubQueryStatDto {
    /// Zero-based position in the request's sub-query list.
    pub index: usize,
    /// Query text as executed.
    pub text: String,
    /// Terminal state.
    pub status: SubQueryStatusDto,
    /// Candidates recalled before alignment and merging.
    pub candidates: usize,
    /// Final hits this sub-query contributed to.
    pub contributed: usize,
    /// Wall-clock time spent in this sub-query.
    pub elapsed_ms: u64,
    /// Failure detail for `failed` and `timed_out`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Whether a result carries its full body or a file-and-range reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ContentStateDto {
    /// `code_chunk` is the full source body.
    #[default]
    Full,
    /// `code_chunk` is a reference because the body exceeded the token budget.
    ReferenceOverLimit,
    /// `code_chunk` is a reference because the source file is unreadable.
    ReferenceFileMissing,
    /// `code_chunk` is a reference because the hit is file-level.
    ReferenceFileLevel,
    /// `code_chunk` is a reference because no chunk record exists for the hit.
    ReferenceChunkMissing,
}

/// Search result item
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct SearchResultItem {
    pub file_path: String,
    pub code_chunk: String,
    pub start_line: u32,
    pub end_line: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entity_type: Option<String>,
    /// Entities associated with this hit (a chunk may contain several).
    /// Each entry carries the stable symbol id joinable against the graph
    /// query interfaces when a relation snapshot is available.
    #[serde(default)]
    pub entities: Vec<SearchEntityRef>,
    /// Unified relevance score (post-fusion).
    pub score: f32,
    /// Retrieval sources that contributed to this result (e.g. "vector", "bm25").
    #[serde(default)]
    pub sources: Vec<String>,
    /// Number of aggregated sub-queries that hit this result's alignment key.
    /// Zero for single-query results.
    #[serde(default)]
    pub contributing_sub_queries: usize,
    /// Whether `code_chunk` is the full body or a reference.
    #[serde(default)]
    pub content_state: ContentStateDto,
    /// True when relation expansion attached at least one neighbour unit.
    #[serde(default)]
    pub expanded: bool,
    /// Number of attached expansion units (forward + backward).
    #[serde(default)]
    pub expanded_nodes: usize,
    /// Attached callee (forward) units.
    #[serde(default)]
    pub forward_nodes: usize,
    /// Attached caller (backward) units.
    #[serde(default)]
    pub backward_nodes: usize,
    /// Forward units dropped as directly inferable from the rendered body.
    #[serde(default)]
    pub omitted_self_evident: usize,
    /// Representative hit of the recall path that lost the hybrid fusion tie.
    ///
    /// Only a reference (chunk id, scores, line range), never a body: the
    /// result itself is still the winning path's chunk. Absent for single-path
    /// hits and non-hybrid strategies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_evidence: Option<SecondaryEvidenceDto>,
}

/// One entity associated with a search hit.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SearchEntityRef {
    /// Stable symbol id, joinable against graph query interfaces. Absent
    /// when no relation snapshot is available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stable_id: Option<String>,
    /// Entity name, when known for this entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Fused score this entity earned on its own when one physical chunk
    /// carries several entities (chunk grouping enabled). Absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<f32>,
}

/// Recall path of a secondary evidence reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RecallPathDto {
    /// Dense vector path.
    Vector,
    /// BM25 full-text path.
    Bm25,
}

/// Reference to the losing recall path's representative chunk.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SecondaryEvidenceDto {
    /// Path the reference belongs to.
    pub path: RecallPathDto,
    /// Chunk id of that path's representative hit.
    pub chunk_id: String,
    /// Path score normalized to `[0, 1]`.
    pub normalized_score: f32,
    /// Raw retrieval score on that path.
    pub raw_score: f32,
    /// One-based start line the path knows about (0 when unknown).
    #[serde(default)]
    pub start_line: u32,
    /// One-based end line the path knows about (0 when unknown).
    #[serde(default)]
    pub end_line: u32,
}

/// Sub-query definition for aggregated search
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SubQueryRequest {
    /// Query text
    pub text: String,
    /// Retrieval channel for this sub-query.
    #[serde(default)]
    pub query_type: SearchChannel,
    /// Weight applied to this sub-query's candidate scores before the
    /// cross-query merge (`score *= weight`, then scores are clamped to the
    /// shared `[0, 1]` evidence domain). Must be finite and in `(0, 1]`.
    #[serde(default = "default_weight")]
    pub weight: f32,
}

/// Aggregated search request
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AggregatedSearchRequest {
    /// Project ID owning the index to search (must be positive).
    pub project_id: i64,
    /// Original user question the sub-queries were derived from.
    ///
    /// Aggregation uses it as the rerank context and for logging. When absent
    /// the caller's sub-query texts are joined, which reads as a synthetic
    /// query to a semantic reranker.
    #[serde(default)]
    pub query: Option<String>,
    /// Decomposed sub-queries
    pub sub_queries: Vec<SubQueryRequest>,
    #[serde(default = "default_limit")]
    pub limit: usize,
    #[serde(default)]
    pub min_score: Option<f32>,
    /// Path filter
    #[serde(default)]
    pub directory_prefix: Option<String>,
    /// Content types to exclude
    #[serde(default)]
    pub exclude_content_types: Vec<String>,
    /// Global exclude patterns
    #[serde(default)]
    pub exclude_patterns: Vec<String>,
    /// Global include patterns
    #[serde(default)]
    pub include_patterns: Vec<String>,
    /// Include only specific category values
    #[serde(default)]
    pub include_categories: Vec<String>,
    /// Exclude specific category values
    #[serde(default)]
    pub exclude_categories: Vec<String>,
    /// Per-request rerank override
    #[serde(default)]
    pub enable_rerank: Option<bool>,
    /// Per-request rerank max candidates override
    #[serde(default)]
    pub rerank_max_candidates: Option<usize>,
    /// Per-request relation-expansion opt-in, applied to the merged hits.
    #[serde(default)]
    pub expand: Option<bool>,
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

fn default_limit() -> usize {
    DEFAULT_SEARCH_LIMIT
}

fn default_weight() -> f32 {
    1.0
}

/// Fuzzy file-path search request over one project's files.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FileSearchRequest {
    /// Project ID owning the file inventory (must be positive).
    pub project_id: i64,
    /// Fuzzy path query text.
    pub query: String,
    #[serde(default = "default_limit")]
    pub limit: usize,
    /// When true, hits carry size and line counts; otherwise paths only.
    #[serde(default)]
    pub detail: bool,
    /// Directory prefix restricting the search.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory_prefix: Option<String>,
    /// Content types to exclude ("test", "generated", "dependency").
    #[serde(default)]
    pub exclude_content_types: Vec<String>,
    /// Glob include patterns.
    #[serde(default)]
    pub include_patterns: Vec<String>,
    /// Glob exclude patterns.
    #[serde(default)]
    pub exclude_patterns: Vec<String>,
}

/// One file-path search hit.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FileSearchItem {
    /// Project-relative path with forward slashes.
    pub path: String,
    /// File size in bytes; present only in the detailed tier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    /// Line count; present only in the detailed tier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_count: Option<u64>,
}

/// File-path search response. The backend pages by limit without a total,
/// so `total` is null.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FileSearchResponse {
    #[serde(flatten)]
    pub page: PageMeta,
    pub items: Vec<FileSearchItem>,
}
