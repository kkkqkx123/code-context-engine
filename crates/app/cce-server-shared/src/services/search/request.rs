//! Wire request execution shared by the HTTP search endpoints and MCP tools.
//!
//! Validation, project resolution, query-spec assembly and response rendering
//! live here so every transport observes the same limits, defaults and errors.

use std::time::Instant;

use cce_api::models::{AggregatedSearchRequest, SearchRequest, SearchResponse, SubQueryRequest};

use super::service::SearchService;
use super::specs::{
    AggregatedQuerySpec, SearchOutcome, SearchServiceError, SharedQueryFields, SingleQuerySpec,
    SubQuerySpec,
};
use crate::services::project;

pub(crate) const MAX_SEARCH_LIMIT: usize = 100;
pub(crate) const MAX_SUB_QUERIES: usize = 10;

/// Validate glob patterns using one shared rule set for all transports.
pub fn validate_glob_patterns(patterns: &[String]) -> Result<(), String> {
    for pattern in patterns {
        if pattern.contains('\0') {
            return Err("contains null byte".to_string());
        }
        if pattern.len() > 1000 {
            return Err("pattern too long (max 1000 chars)".to_string());
        }
        if pattern.is_empty() {
            return Err("pattern is empty".to_string());
        }
        if pattern.starts_with('/') {
            return Err("pattern must be a relative path (cannot start with '/')".to_string());
        }
        if pattern.contains("***") {
            return Err("pattern contains invalid consecutive wildcards '***'".to_string());
        }
    }
    Ok(())
}

fn validate_limit(limit: usize) -> Result<(), SearchServiceError> {
    if limit == 0 || limit > MAX_SEARCH_LIMIT {
        return Err(SearchServiceError::InvalidInput(format!(
            "Invalid limit: {limit}. Must be between 1 and {MAX_SEARCH_LIMIT}"
        )));
    }
    Ok(())
}

fn validate_shared_fields(
    min_score: Option<f32>,
    rerank_max_candidates: Option<usize>,
) -> Result<(), SearchServiceError> {
    if let Some(score) = min_score
        && (!score.is_finite() || !(0.0..=1.0).contains(&score))
    {
        return Err(SearchServiceError::InvalidInput(
            "min_score must be finite and in [0, 1]".to_string(),
        ));
    }
    if rerank_max_candidates == Some(0) {
        return Err(SearchServiceError::InvalidInput(
            "rerank_max_candidates must be at least 1".to_string(),
        ));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)] // Mirrors the shared wire tuning fields of both request DTOs.
fn build_shared_fields(
    limit: usize,
    min_score: Option<f32>,
    enable_rerank: Option<bool>,
    rerank_max_candidates: Option<usize>,
    directory_prefix: Option<String>,
    exclude_content_types: &[String],
    include_categories: &[String],
    exclude_categories: &[String],
    exclude_patterns: Vec<String>,
    include_patterns: Vec<String>,
    query_intent: Option<&str>,
    expand: Option<bool>,
) -> Result<SharedQueryFields, SearchServiceError> {
    validate_limit(limit)?;
    validate_shared_fields(min_score, rerank_max_candidates)?;
    validate_glob_patterns(&exclude_patterns).map_err(|error| {
        SearchServiceError::InvalidInput(format!("Invalid exclude pattern: {error}"))
    })?;
    validate_glob_patterns(&include_patterns).map_err(|error| {
        SearchServiceError::InvalidInput(format!("Invalid include pattern: {error}"))
    })?;

    let mut parsed_content_types = Vec::with_capacity(exclude_content_types.len());
    for raw in exclude_content_types {
        parsed_content_types.push(SearchService::parse_exclude_content_type(raw)?);
    }
    let mut parsed_include_categories = Vec::with_capacity(include_categories.len());
    for raw in include_categories {
        parsed_include_categories.push(SearchService::parse_file_category(raw, "include")?);
    }
    let mut parsed_exclude_categories = Vec::with_capacity(exclude_categories.len());
    for raw in exclude_categories {
        parsed_exclude_categories.push(SearchService::parse_file_category(raw, "exclude")?);
    }
    let intent = SearchService::parse_query_intent(query_intent)?;

    Ok(SharedQueryFields {
        limit: Some(limit),
        min_score,
        enable_rerank,
        rerank_max_candidates,
        directory_prefix,
        exclude_content_types: parsed_content_types,
        include_categories: parsed_include_categories,
        exclude_categories: parsed_exclude_categories,
        exclude_patterns,
        include_patterns,
        query_intent: intent,
        expand: expand.unwrap_or(false),
    })
}

fn outcome_into_response(outcome: SearchOutcome, elapsed_ms: u64) -> SearchResponse {
    SearchResponse {
        success: true,
        total: outcome.total,
        returned: outcome.items.len(),
        items: outcome.items,
        elapsed_ms,
        sources_used: outcome.sources,
        failed_sub_queries: outcome.failed_sub_queries,
        planned_sub_queries: outcome.planned_sub_queries,
        executed_sub_queries: outcome.executed_sub_queries,
        succeeded_sub_queries: outcome.succeeded_sub_queries,
        sub_query_cache_hits: outcome.sub_query_cache_hits,
        from_cache: outcome.from_cache,
        relation_epoch: outcome.relation_epoch,
        relation_stale: outcome.relation_stale,
        sub_query_stats: outcome.sub_query_stats,
        stages: outcome.stages,
    }
}

impl<'a> SearchService<'a> {
    async fn resolve_project(
        &self,
        project_id: Option<i64>,
        project_path: Option<&str>,
    ) -> Result<i64, SearchServiceError> {
        project::resolve_project_id(project_id, project_path, self.state)
            .await
            .map_err(|error| SearchServiceError::ProjectRequest {
                code: error.error_code(),
                message: error.to_string(),
            })
    }

    /// Execute one single-search wire request end to end.
    pub async fn execute_single_request(
        &self,
        request: SearchRequest,
    ) -> Result<SearchResponse, SearchServiceError> {
        let start = Instant::now();
        if request.query.trim().is_empty() {
            return Err(SearchServiceError::InvalidRequest(
                "The query text cannot be empty".to_string(),
            ));
        }
        let fields = build_shared_fields(
            request.limit,
            request.min_score,
            request.enable_rerank,
            request.rerank_max_candidates,
            request.directory_prefix,
            &request.exclude_content_types,
            &request.include_categories,
            &request.exclude_categories,
            request.exclude_patterns,
            request.include_patterns,
            request.query_intent.as_deref(),
            request.expand,
        )?;
        let query_type = if request.query_type.trim().is_empty() {
            "hybrid"
        } else {
            request.query_type.as_str()
        };
        let sources = SearchService::parse_search_sources(query_type, "query type")?;
        let project_id = self
            .resolve_project(request.project_id, request.project_path.as_deref())
            .await?;
        let spec = SingleQuerySpec {
            query: request.query,
            sources,
            fields,
        };
        let outcome = self.run_single(project_id, spec).await?;
        let elapsed_ms = start.elapsed().as_millis() as u64;
        Ok(outcome_into_response(outcome, elapsed_ms))
    }

    /// Execute one aggregated-search wire request end to end.
    pub async fn execute_aggregated_request(
        &self,
        request: AggregatedSearchRequest,
    ) -> Result<SearchResponse, SearchServiceError> {
        let start = Instant::now();
        if request.sub_queries.is_empty() || request.sub_queries.len() > MAX_SUB_QUERIES {
            return Err(SearchServiceError::InvalidInput(format!(
                "Invalid sub-query count: {}. Must be between 1 and {MAX_SUB_QUERIES}",
                request.sub_queries.len()
            )));
        }
        let fields = build_shared_fields(
            request.limit,
            request.min_score,
            request.enable_rerank,
            request.rerank_max_candidates,
            request.directory_prefix,
            &request.exclude_content_types,
            &request.include_categories,
            &request.exclude_categories,
            request.exclude_patterns,
            request.include_patterns,
            request.query_intent.as_deref(),
            request.expand,
        )?;
        let sub_queries = parse_sub_queries(&request.sub_queries)?;
        let project_id = self
            .resolve_project(request.project_id, request.project_path.as_deref())
            .await?;
        let spec = AggregatedQuerySpec {
            query: request.query,
            sub_queries,
            fields,
        };
        let outcome = self.run_aggregated(project_id, spec).await?;
        let elapsed_ms = start.elapsed().as_millis() as u64;
        Ok(outcome_into_response(outcome, elapsed_ms))
    }
}

fn parse_sub_queries(raw: &[SubQueryRequest]) -> Result<Vec<SubQuerySpec>, SearchServiceError> {
    let mut sub_queries = Vec::with_capacity(raw.len());
    for sq in raw {
        if sq.text.trim().is_empty() {
            return Err(SearchServiceError::InvalidInput(
                "Sub-query text cannot be empty".to_string(),
            ));
        }
        let query_type = if sq.query_type.trim().is_empty() {
            "hybrid"
        } else {
            sq.query_type.as_str()
        };
        let sources = SearchService::parse_search_sources(query_type, "query type in sub-query")?;
        if !sq.weight.is_finite() || sq.weight <= 0.0 || sq.weight > 1.0 {
            return Err(SearchServiceError::InvalidInput(format!(
                "Invalid weight in sub-query '{}': must be finite and in (0, 1]",
                sq.text
            )));
        }
        sub_queries.push(SubQuerySpec {
            text: sq.text.clone(),
            sources,
            weight: sq.weight,
        });
    }
    Ok(sub_queries)
}

#[cfg(test)]
mod tests {
    use super::validate_glob_patterns;

    #[test]
    fn glob_validation_accepts_normal_relative_patterns() {
        assert!(
            validate_glob_patterns(&["src/**/*.rs".to_string(), "tests/*".to_string()]).is_ok()
        );
    }

    #[test]
    fn glob_validation_rejects_invalid_patterns() {
        for pattern in ["", "/abs/path", "a/***", "nul\0byte", &"x".repeat(1001)] {
            assert!(
                validate_glob_patterns(&[pattern.to_string()]).is_err(),
                "must reject {pattern:?}"
            );
        }
    }

    #[test]
    fn wire_search_requests_reject_unknown_fields() {
        let bad_single = serde_json::from_str::<cce_api::models::SearchRequest>(
            r#"{"query":"main","unknown_knob":true}"#,
        );
        assert!(bad_single.is_err());
        let bad_agg = serde_json::from_str::<cce_api::models::AggregatedSearchRequest>(
            r#"{"sub_queries":[],"extra":1}"#,
        );
        assert!(bad_agg.is_err());
    }
}
