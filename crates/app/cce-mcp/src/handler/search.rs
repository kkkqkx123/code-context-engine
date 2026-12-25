//! Search tool arguments and implementations for the MCP surface.
//!
//! Hybrid and keyword search delegate to the shared query service and the
//! orchestrator keyword tool, so MCP and the HTTP surface observe the same
//! runtime parameters and item shapes.

use cce_api::models::{
    AggregatedSearchRequest, FileSearchResponse, KeywordSearchItem, KeywordSearchResult, PageMeta,
    SearchChannel, SearchRequest, SubQueryRequest,
};
use cce_server_shared::context::SharedContext;
use cce_server_shared::services::search::{FileSearchSpec, SearchService};
use cce_server_shared::services::tools::{self, KeywordOperator, KeywordSpec};
use cce_types::error_codes;
use rmcp::model::CallToolResult;

use super::support::{tool_failure, tool_service_failure, tool_success};
use std::sync::Arc;

/// Arguments for hybrid search.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct SearchArgs {
    /// Project ID to search within (required).
    #[schemars(range(min = 1))]
    pub project_id: i64,
    /// Natural-language or code query string.
    pub query: String,
    /// Maximum number of results to return (default 10).
    #[serde(default)]
    #[schemars(range(min = 1, max = cce_api::models::MAX_SEARCH_LIMIT))]
    pub limit: Option<usize>,
    /// Retrieval source: vector, bm25, or hybrid (default).
    #[serde(default)]
    #[schemars(extend("enum" = ["vector", "bm25", "hybrid"]))]
    pub query_type: Option<String>,
    /// Minimum unified score; results below are dropped.
    #[serde(default)]
    pub min_score: Option<f32>,
    /// Optional directory prefix to restrict results (e.g. "src/parser").
    #[serde(default)]
    pub directory_prefix: Option<String>,
    /// Glob exclude patterns.
    #[serde(default)]
    pub exclude_patterns: Option<Vec<String>>,
    /// Glob include patterns.
    #[serde(default)]
    pub include_patterns: Option<Vec<String>>,
    /// Content types to exclude (test, generated, dependency).
    #[serde(default)]
    #[schemars(extend("items" = { "type": "string", "enum": ["test", "generated", "dependency"] }))]
    pub exclude_content_types: Option<Vec<String>>,
    /// File categories to include (code, config, documentation, schema, other).
    #[serde(default)]
    #[schemars(extend("items" = { "type": "string", "enum": ["code", "config", "documentation", "schema", "other"] }))]
    pub include_categories: Option<Vec<String>>,
    /// File categories to exclude.
    #[serde(default)]
    #[schemars(extend("items" = { "type": "string", "enum": ["code", "config", "documentation", "schema", "other"] }))]
    pub exclude_categories: Option<Vec<String>>,
    /// Rerank master switch override.
    #[serde(default)]
    pub enable_rerank: Option<bool>,
    /// Rerank candidate budget override.
    #[serde(default)]
    pub rerank_max_candidates: Option<usize>,
    /// Opt-in relation expansion: resolve call-graph neighbours for top hits.
    #[serde(default)]
    pub expand: Option<bool>,
}

/// One sub-query of an aggregated search.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct AggregatedSubQueryArg {
    /// Query text (must not be blank).
    #[schemars(length(min = 1))]
    pub text: String,
    /// Retrieval source for this sub-query: vector, bm25, or hybrid (default).
    #[serde(default)]
    #[schemars(extend("enum" = ["vector", "bm25", "hybrid"]))]
    pub query_type: Option<String>,
    /// Share of the merged score this sub-query can contribute, in (0, 1].
    /// Defaults to 1.0. The schema uses a closed interval because JSON Schema
    /// cannot express an exclusive lower bound; runtime validation keeps (0, 1].
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub weight: Option<f32>,
}

/// Arguments for aggregated (multi sub-query) search.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct AggregatedSearchArgs {
    /// Project ID to search within (required).
    #[schemars(range(min = 1))]
    pub project_id: i64,
    /// Original question the sub-queries were derived from. Used as the rerank
    /// context; when absent the sub-query texts are joined, which a semantic
    /// reranker reads as a synthetic query.
    #[serde(default)]
    pub query: Option<String>,
    /// Sub-queries to run concurrently and merge (1 to 10).
    #[schemars(length(min = 1, max = cce_api::models::MAX_SUB_QUERIES))]
    pub sub_queries: Vec<AggregatedSubQueryArg>,
    /// Maximum number of merged results (default 10).
    #[serde(default)]
    #[schemars(range(min = 1, max = cce_api::models::MAX_SEARCH_LIMIT))]
    pub limit: Option<usize>,
    /// Minimum merged score; results below are dropped.
    #[serde(default)]
    pub min_score: Option<f32>,
    /// Optional directory prefix to restrict results (e.g. "src/parser").
    #[serde(default)]
    pub directory_prefix: Option<String>,
    /// Glob exclude patterns.
    #[serde(default)]
    pub exclude_patterns: Option<Vec<String>>,
    /// Glob include patterns.
    #[serde(default)]
    pub include_patterns: Option<Vec<String>>,
    /// Content types to exclude (test, generated, dependency).
    #[serde(default)]
    #[schemars(extend("items" = { "type": "string", "enum": ["test", "generated", "dependency"] }))]
    pub exclude_content_types: Option<Vec<String>>,
    /// File categories to include (code, config, documentation, schema, other).
    #[serde(default)]
    #[schemars(extend("items" = { "type": "string", "enum": ["code", "config", "documentation", "schema", "other"] }))]
    pub include_categories: Option<Vec<String>>,
    /// File categories to exclude.
    #[serde(default)]
    #[schemars(extend("items" = { "type": "string", "enum": ["code", "config", "documentation", "schema", "other"] }))]
    pub exclude_categories: Option<Vec<String>>,
    /// Rerank master switch override.
    #[serde(default)]
    pub enable_rerank: Option<bool>,
    /// Rerank candidate budget override.
    #[serde(default)]
    pub rerank_max_candidates: Option<usize>,
    /// Opt-in relation expansion: resolve call-graph neighbours for top hits.
    #[serde(default)]
    pub expand: Option<bool>,
}

/// Arguments for fuzzy file-path search.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct FileSearchArgs {
    /// Project ID to search within (required).
    #[schemars(range(min = 1))]
    pub project_id: i64,
    /// Fuzzy filename query.
    #[schemars(length(min = 1))]
    pub query: String,
    /// Maximum number of hits (default 10).
    #[serde(default)]
    #[schemars(range(min = 1, max = cce_api::models::MAX_SEARCH_LIMIT))]
    pub limit: Option<usize>,
    /// When true attach size and line counts, otherwise paths only.
    #[serde(default)]
    pub detail: Option<bool>,
    /// Optional directory prefix to restrict results (e.g. "src/parser").
    #[serde(default)]
    pub directory_prefix: Option<String>,
    /// Glob exclude patterns.
    #[serde(default)]
    pub exclude_patterns: Option<Vec<String>>,
    /// Glob include patterns.
    #[serde(default)]
    pub include_patterns: Option<Vec<String>>,
    /// Content types to exclude (test, generated, dependency).
    #[serde(default)]
    #[schemars(extend("items" = { "type": "string", "enum": ["test", "generated", "dependency"] }))]
    pub exclude_content_types: Option<Vec<String>>,
}

/// Arguments for keyword (BM25) search.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct KeywordSearchArgs {
    /// Project ID to search within (required).
    #[schemars(range(min = 1))]
    pub project_id: i64,
    /// Keyword query string.
    pub query: String,
    /// Maximum number of results (default 10).
    #[serde(default)]
    #[schemars(range(min = 1, max = cce_api::models::MAX_SEARCH_LIMIT))]
    pub limit: Option<usize>,
    /// Number of results to skip for pagination (default 0).
    #[serde(default)]
    pub offset: Option<usize>,
    /// Term operator combining query terms: "or" (default) or "and".
    #[serde(default)]
    #[schemars(extend("enum" = ["or", "and"]))]
    pub term_operator: Option<String>,
}

/// Parse an optional wire channel label; absent means hybrid.
fn channel_of(raw: Option<&str>) -> Result<SearchChannel, CallToolResult> {
    match raw {
        None => Ok(SearchChannel::Hybrid),
        Some(label) => SearchChannel::parse(label).ok_or_else(|| {
            tool_failure(
                error_codes::INVALID_INPUT,
                format!("unknown query_type '{label}': expected vector, bm25, or hybrid"),
            )
        }),
    }
}

/// Run a hybrid search tool call through the shared HTTP search pipeline.
pub async fn search(
    state: &Arc<SharedContext>,
    args: SearchArgs,
) -> Result<CallToolResult, rmcp::ErrorData> {
    let query_type = match channel_of(args.query_type.as_deref()) {
        Ok(channel) => channel,
        Err(failure) => return Ok(failure),
    };
    let request = SearchRequest {
        project_id: args.project_id,
        query: args.query,
        query_type,
        limit: args.limit.unwrap_or(cce_api::models::DEFAULT_SEARCH_LIMIT),
        min_score: args.min_score,
        directory_prefix: args.directory_prefix,
        exclude_patterns: args.exclude_patterns.unwrap_or_default(),
        include_patterns: args.include_patterns.unwrap_or_default(),
        exclude_content_types: args.exclude_content_types.unwrap_or_default(),
        include_categories: args.include_categories.unwrap_or_default(),
        exclude_categories: args.exclude_categories.unwrap_or_default(),
        enable_rerank: args.enable_rerank,
        rerank_max_candidates: args.rerank_max_candidates,
        expand: args.expand,
    };
    match SearchService::new(state)
        .execute_single_request(request)
        .await
    {
        Ok(response) => Ok(tool_success(response)),
        Err(error) => Ok(tool_failure(error.error_code(), error.to_string())),
    }
}

/// Run an aggregated (multi sub-query) search tool call through the shared pipeline.
pub async fn aggregated_search(
    state: &Arc<SharedContext>,
    args: AggregatedSearchArgs,
) -> Result<CallToolResult, rmcp::ErrorData> {
    let mut sub_queries = Vec::with_capacity(args.sub_queries.len());
    for sub in args.sub_queries {
        let query_type = match channel_of(sub.query_type.as_deref()) {
            Ok(channel) => channel,
            Err(failure) => return Ok(failure),
        };
        sub_queries.push(SubQueryRequest {
            text: sub.text,
            query_type,
            weight: sub.weight.unwrap_or(1.0),
        });
    }
    let request = AggregatedSearchRequest {
        project_id: args.project_id,
        query: args.query,
        sub_queries,
        limit: args.limit.unwrap_or(cce_api::models::DEFAULT_SEARCH_LIMIT),
        min_score: args.min_score,
        exclude_content_types: args.exclude_content_types.unwrap_or_default(),
        exclude_patterns: args.exclude_patterns.unwrap_or_default(),
        include_patterns: args.include_patterns.unwrap_or_default(),
        directory_prefix: args.directory_prefix,
        include_categories: args.include_categories.unwrap_or_default(),
        exclude_categories: args.exclude_categories.unwrap_or_default(),
        enable_rerank: args.enable_rerank,
        rerank_max_candidates: args.rerank_max_candidates,
        expand: args.expand,
    };
    match SearchService::new(state)
        .execute_aggregated_request(request)
        .await
    {
        Ok(response) => Ok(tool_success(response)),
        Err(error) => Ok(tool_failure(error.error_code(), error.to_string())),
    }
}

/// Run a fuzzy file-path search tool call.
///
/// Delegates to the shared query service so MCP and future HTTP callers
/// share the coordinator policy: the local branch walks the project
/// directory, branches without live files rank indexed file rows instead.
#[allow(clippy::too_many_lines)]
pub async fn file_search(
    state: &Arc<SharedContext>,
    args: FileSearchArgs,
) -> Result<CallToolResult, rmcp::ErrorData> {
    if args.project_id <= 0 {
        return Ok(tool_failure(
            error_codes::INVALID_INPUT,
            format!("file search failed: invalid project_id {}", args.project_id),
        ));
    }
    if args.query.trim().is_empty() {
        return Ok(tool_failure(
            error_codes::INVALID_INPUT,
            "file search failed: invalid query: query must not be empty".to_string(),
        ));
    }
    let limit = args.limit.unwrap_or(cce_api::models::DEFAULT_SEARCH_LIMIT);
    if limit == 0 || limit > cce_api::models::MAX_SEARCH_LIMIT {
        return Ok(tool_failure(
            error_codes::INVALID_INPUT,
            format!(
                "file search failed: invalid limit {limit}: must be 1..={}",
                cce_api::models::MAX_SEARCH_LIMIT
            ),
        ));
    }
    let service = SearchService::new(state);
    let mut exclude_content_types = Vec::new();
    for raw in args.exclude_content_types.clone().unwrap_or_default() {
        match SearchService::parse_exclude_content_type(&raw) {
            Ok(content_type) => exclude_content_types.push(content_type),
            Err(error) => {
                return Ok(tool_failure(error.error_code(), error.to_string()));
            }
        }
    }
    let spec = FileSearchSpec {
        query: args.query.clone(),
        limit,
        detail: args.detail.unwrap_or(false),
        directory_prefix: args.directory_prefix.clone(),
        exclude_content_types,
        include_patterns: args.include_patterns.clone().unwrap_or_default(),
        exclude_patterns: args.exclude_patterns.clone().unwrap_or_default(),
    };
    match service.run_file_search(args.project_id, spec).await {
        Ok(outcome) => {
            let returned = outcome.items.len();
            Ok(tool_success(FileSearchResponse {
                page: PageMeta::unknown(returned, limit),
                items: outcome
                    .items
                    .into_iter()
                    .map(|item| cce_api::models::FileSearchItem {
                        path: item.path,
                        size_bytes: item.size_bytes,
                        line_count: item.line_count,
                    })
                    .collect(),
            }))
        }
        Err(error) => Ok(tool_failure(error.error_code(), error.to_string())),
    }
}

/// Run a keyword (BM25) search tool call.
pub async fn keyword_search(
    state: &Arc<SharedContext>,
    args: KeywordSearchArgs,
) -> Result<CallToolResult, rmcp::ErrorData> {
    let top_n = args.limit.unwrap_or(cce_api::models::DEFAULT_SEARCH_LIMIT);
    if !(1..=cce_api::models::MAX_SEARCH_LIMIT).contains(&top_n) {
        return Ok(tool_failure(
            error_codes::INVALID_INPUT,
            format!(
                "keyword_search failed: limit must be in 1..={}, got {top_n}",
                cce_api::models::MAX_SEARCH_LIMIT
            ),
        ));
    }
    let operator = match KeywordOperator::parse(args.term_operator.as_deref()) {
        Ok(operator) => operator,
        Err(error) => return Ok(tool_service_failure(&error)),
    };
    let spec = KeywordSpec {
        query: args.query.clone(),
        top_n,
        project_id: args.project_id,
        epoch: None,
        offset: args.offset.unwrap_or(0),
        operator,
    };
    match tools::keyword_search(state, spec).await {
        Ok(response) => {
            let returned = response.returned;
            Ok(tool_success(KeywordSearchResult {
                query: response.query,
                page: PageMeta::unknown(returned, top_n),
                results: response
                    .results
                    .into_iter()
                    .map(|item| KeywordSearchItem {
                        chunk_id: item.chunk_id,
                        score: item.score,
                        file_path: item.file_path,
                        title: item.title,
                        snippet: item.snippet,
                        start_line: item.start_line,
                        end_line: item.end_line,
                    })
                    .collect(),
            }))
        }
        Err(error) => Ok(tool_service_failure(&error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_args_optionals_default_to_none() {
        let args: SearchArgs =
            serde_json::from_value(serde_json::json!({"project_id": 3, "query": "fold"}))
                .expect("minimal search args deserialize");
        assert_eq!(args.project_id, 3);
        assert!(args.limit.is_none());
        assert!(args.query_type.is_none());
        assert!(args.expand.is_none());
    }

    #[test]
    fn aggregated_args_default_optionals() {
        let args: AggregatedSearchArgs = serde_json::from_value(serde_json::json!({
            "project_id": 3,
            "sub_queries": [{"text": "fold"}, {"text": "cache", "weight": 0.5}],
        }))
        .expect("minimal aggregated args deserialize");
        assert_eq!(args.sub_queries.len(), 2);
        assert!(args.sub_queries[0].query_type.is_none());
        assert!(args.sub_queries[0].weight.is_none());
        assert_eq!(args.sub_queries[1].weight, Some(0.5));
        assert!(args.query.is_none());
        assert!(args.limit.is_none());
        assert!(args.expand.is_none());
    }

    #[test]
    fn keyword_args_pagination_defaults_to_none() {
        let args: KeywordSearchArgs =
            serde_json::from_value(serde_json::json!({"project_id": 3, "query": "OnceCell"}))
                .expect("minimal keyword args deserialize");
        assert!(args.limit.is_none());
        assert!(args.offset.is_none());
        assert!(args.term_operator.is_none());
    }

    #[test]
    fn file_search_args_optionals_default_to_none() {
        let args: FileSearchArgs =
            serde_json::from_value(serde_json::json!({"project_id": 3, "query": "main"}))
                .expect("minimal file search args deserialize");
        assert_eq!(args.project_id, 3);
        assert!(args.limit.is_none());
        assert!(args.detail.is_none());
        assert!(args.directory_prefix.is_none());
        assert!(args.include_patterns.is_none());
        assert!(args.exclude_patterns.is_none());
        assert!(args.exclude_content_types.is_none());
    }

    #[test]
    fn search_schema_carries_value_constraints() {
        use schemars::schema_for;

        let schema = serde_json::to_value(schema_for!(SearchArgs)).expect("schema serializes");
        let props = &schema["properties"];
        assert_eq!(props["project_id"]["minimum"], 1);
        assert_eq!(props["limit"]["minimum"], 1);
        assert_eq!(props["limit"]["maximum"], cce_api::models::MAX_SEARCH_LIMIT);
        let query_type = props["query_type"]["enum"]
            .as_array()
            .expect("query_type enum is present");
        assert_eq!(query_type.len(), 3);
    }

    #[test]
    fn aggregated_schema_carries_sub_query_bounds() {
        use schemars::schema_for;

        let schema =
            serde_json::to_value(schema_for!(AggregatedSearchArgs)).expect("schema serializes");
        let props = &schema["properties"];
        assert_eq!(props["sub_queries"]["minItems"], 1);
        assert_eq!(
            props["sub_queries"]["maxItems"],
            cce_api::models::MAX_SUB_QUERIES
        );
    }

    #[test]
    fn search_schema_carries_array_element_enums() {
        use schemars::schema_for;

        let schema = serde_json::to_value(schema_for!(SearchArgs)).expect("schema serializes");
        let props = &schema["properties"];

        let content_types = props["exclude_content_types"]["items"]["enum"]
            .as_array()
            .expect("exclude_content_types items enum is present");
        assert!(content_types.iter().any(|v| v == "test"));
        assert!(content_types.iter().any(|v| v == "dependency"));

        let include_categories = props["include_categories"]["items"]["enum"]
            .as_array()
            .expect("include_categories items enum is present");
        assert_eq!(include_categories.len(), 5);
        assert!(include_categories.iter().any(|v| v == "code"));
        assert!(include_categories.iter().any(|v| v == "documentation"));

        let exclude_categories = props["exclude_categories"]["items"]["enum"]
            .as_array()
            .expect("exclude_categories items enum is present");
        assert_eq!(exclude_categories.len(), 5);
    }
}
