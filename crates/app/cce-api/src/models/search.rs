//! Search models

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// Search request
#[derive(Debug, Serialize, Deserialize, Default, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchRequest {
    /// Project ID for scoping the query (optional if project_path is provided)
    #[serde(default)]
    pub project_id: Option<i64>,
    /// Project root path (optional if project_id is provided)
    #[serde(default)]
    pub project_path: Option<String>,
    pub query: String,
    #[serde(default = "default_query_type")]
    pub query_type: String,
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
    /// Intent hint ("semantic", "keyword", "hybrid", "entity") that only adjusts
    /// fusion weights when the server enables intent-based weights; it does not
    /// change which recall channels run. `None` means auto-detect.
    #[serde(default)]
    pub query_intent: Option<String>,
    /// Per-request relation-expansion opt-in. When `Some(true)` the server
    /// resolves call-graph neighbours for the top-N hits and annotates them
    /// into `code_chunk`; `None` defers to the project configuration.
    #[serde(default)]
    pub expand: Option<bool>,
}

/// Search response shared by single and aggregated search endpoints
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct SearchResponse {
    pub success: bool,
    /// Number of final hits in this result set after fusion and limiting.
    /// Prefer `returned` when checking how many items this page contains.
    pub total: usize,
    /// Number of items in this response (after limiting).
    #[serde(default)]
    pub returned: usize,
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
    /// Relation epoch the backing index was at when the query ran, when a
    /// relation snapshot is available. Lets callers judge result freshness
    /// against graph query versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relation_epoch: Option<i64>,
    /// True when the serving relation snapshot reports itself stale.
    #[serde(default)]
    pub relation_stale: bool,
    /// Per-sub-query accounting in caller order (empty for single queries and
    /// for a fully cached aggregate answer, where nothing ran).
    ///
    /// `failed_sub_queries` says a sub-query did not contribute; this says
    /// whether it erred, timed out or simply matched nothing, and how much of
    /// what it recalled survived the merge.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sub_query_stats: Vec<SubQueryStatDto>,
    /// Per-call stage accounting (zero when the answer came from cache).
    #[serde(default)]
    pub stages: QueryStageTimingsDto,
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

/// Per-call query stage accounting shared by single and aggregated search.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema, Default)]
pub struct QueryStageTimingsDto {
    /// Wall-clock time spent resolving the project and building the query coordinator.
    pub coordinator_ms: u64,
    /// Wall-clock time spent loading the epoch view for the query.
    pub filter_ms: u64,
    /// Wall-clock time spent building the query cache key.
    pub cache_key_ms: u64,
    /// Wall-clock time spent rewriting the query before recall.
    pub rewrite_ms: u64,
    /// Wall-clock time spent producing the query embedding.
    pub embedding_ms: u64,
    /// Time spent inside the embedding transport, including connection setup.
    pub embedding_provider_ms: u64,
    /// Provider time of the first transport call made by this client.
    pub embedding_first_ms: u64,
    /// Time spent in embedding batching and resilience orchestration.
    pub embedding_overhead_ms: u64,
    /// Number of query embeddings served without a remote call.
    pub embedding_cache_hits: u64,
    /// Wall-clock time spent in the vector engine search.
    pub vector_search_ms: u64,
    /// Wall-clock time spent in BM25 recall.
    pub bm25_retrieval_ms: u64,
    /// Wall-clock time spent fusing recall paths, including key completion.
    pub fusion_ms: u64,
    /// Wall-clock time spent enriching and post-processing results.
    pub post_process_ms: u64,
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
    /// Primary matched entity name (at most one element); `entity_ids` lists
    /// all contributing entity IDs and may be longer than `entity_names`.
    #[serde(default)]
    pub entity_names: Vec<String>,
    /// All entity IDs associated with this result (a chunk may contain
    /// multiple entities).
    #[serde(default)]
    pub entity_ids: Vec<i64>,
    /// Stable symbol IDs for the hit's entities, joinable against the graph
    /// query interfaces. Empty when no relation snapshot is available.
    #[serde(default)]
    pub stable_symbol_ids: Vec<String>,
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
    /// Per-entity fused scores when one physical chunk carries several
    /// entities (chunk grouping is enabled). Empty otherwise.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entity_scores: Vec<EntityScoreDto>,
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

/// Fused score of one entity inside a multi-entity chunk group.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct EntityScoreDto {
    /// Entity the score belongs to.
    pub entity_id: i64,
    /// Fused score that entity earned on its own alignment key.
    pub score: f32,
}

/// Sub-query definition for aggregated search
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SubQueryRequest {
    /// Query text
    pub text: String,
    /// Query type (vector, bm25, hybrid)
    #[serde(default = "default_subquery_type")]
    pub query_type: String,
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
    /// Project ID for scoping the query (optional if project_path is provided)
    #[serde(default)]
    pub project_id: Option<i64>,
    /// Project root path (optional if project_id is provided)
    #[serde(default)]
    pub project_path: Option<String>,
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
    /// Intent hint applied to every sub-query ("semantic", "keyword", "hybrid",
    /// "entity"); only affects fusion weights when intent-based weights are
    /// enabled on the server. `None` auto-detects per sub-query text.
    #[serde(default)]
    pub query_intent: Option<String>,
    /// Per-request relation-expansion opt-in, applied to the merged hits.
    #[serde(default)]
    pub expand: Option<bool>,
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

fn default_query_type() -> String {
    "hybrid".to_string()
}

fn default_limit() -> usize {
    10
}

fn default_subquery_type() -> String {
    "hybrid".to_string()
}

fn default_weight() -> f32 {
    1.0
}
