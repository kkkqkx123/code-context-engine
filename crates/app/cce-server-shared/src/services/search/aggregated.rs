//! Aggregated query execution.

use super::convert::*;
use super::service::*;
use super::specs::*;
use std::time::Instant;

use cce_orchestrator::query::aggregation::validate_plan;
use cce_orchestrator::query::types::SearchConfig;
use cce_orchestrator::query::{AggregatedQueryOptions, FilterOptions, QueryOptions, SubQuery};

impl<'a> SearchService<'a> {
    pub async fn run_aggregated(
        &self,
        project_id: i64,
        spec: AggregatedQuerySpec,
    ) -> Result<SearchOutcome, SearchServiceError> {
        let service_started = Instant::now();
        let (relation_epoch, relation_stale) = self.relation_version(project_id).await;
        let entry = self.load_entry(project_id).await?;
        let fields = &spec.fields;
        let mut global_config = SearchConfig::default();
        Self::merge_search_config(&mut global_config, &entry);
        global_config.result = {
            let mut result = entry.config.search.result.clone();
            result.limit = fields.limit.unwrap_or(result.limit);
            result
        };
        if let Some(min_score) = fields.min_score {
            global_config.result.min_score = min_score;
        }
        if let Some(max_candidates) = fields.rerank_max_candidates {
            global_config.rerank.max_candidates = max_candidates;
        }
        let path_probe = QueryOptions {
            directory_prefix: fields.directory_prefix.clone(),
            exclude_content_types: fields.exclude_content_types.clone(),
            include_patterns: fields.include_patterns.clone(),
            exclude_patterns: fields.exclude_patterns.clone(),
            ..QueryOptions::new("", project_id)
        };
        let resolver = self
            .expansion_resolver(
                project_id,
                &entry,
                &mut global_config.annotation,
                &path_probe,
                fields.expand,
            )
            .await;

        let has_filters = fields.directory_prefix.is_some()
            || !fields.exclude_content_types.is_empty()
            || !fields.include_categories.is_empty()
            || !fields.exclude_categories.is_empty();
        let filters = has_filters.then(|| FilterOptions {
            directory_prefix: fields.directory_prefix.clone(),
            exclude_content_types: fields.exclude_content_types.clone(),
            include_categories: fields.include_categories.clone(),
            exclude_categories: fields.exclude_categories.clone(),
        });
        // A caller-supplied question is the only context a semantic reranker can
        // score against. Joining the sub-query texts is the fallback, kept for
        // callers that only ever had a decomposition at hand.
        let original_query = spec
            .query
            .as_deref()
            .map(str::trim)
            .filter(|query| !query.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                spec.sub_queries
                    .iter()
                    .map(|sub| sub.text.clone())
                    .collect::<Vec<_>>()
                    .join(" + ")
            });
        let agg_options = AggregatedQueryOptions {
            original_query,
            project_id,
            sub_queries: spec
                .sub_queries
                .into_iter()
                .map(|sub| SubQuery {
                    text: sub.text,
                    sources: sub.sources,
                    weight: sub.weight,
                })
                .collect(),
            global_config,
            filters,
            exclude_patterns: fields.exclude_patterns.clone(),
            include_patterns: fields.include_patterns.clone(),
            enable_rerank: fields.enable_rerank,
            enable_result_filter: None,
            query_intent: fields.query_intent,
            relation_epoch,
            neighbour_resolver: resolver,
        };

        // Reject plans that cannot produce a result before any retrieval is
        // spent on them. The engine repeats the check as its own guard; doing it
        // here maps the failure onto the request-validation error the transport
        // already knows how to report.
        validate_plan(
            &agg_options.sub_queries,
            agg_options.global_config.result.min_score,
            agg_options.global_config.aggregation.score_strategy,
        )
        .map_err(SearchServiceError::InvalidInput)?;

        let coordinator = self.build_coordinator(project_id, &entry).await?;
        let coordinator_ms = service_started.elapsed().as_millis() as u64;
        let mut result = coordinator
            .search_aggregated(&agg_options)
            .await
            .map_err(|error| SearchServiceError::Execution(error.to_string()))?;
        result.stages.coordinator_ms = coordinator_ms;
        let items = self.convert_items(project_id, result.items).await;
        Ok(SearchOutcome {
            total: result.total,
            items,
            elapsed_ms: result.elapsed_ms,
            sources: result.sources,
            failed_sub_queries: result.failed_sub_queries,
            planned_sub_queries: result.planned_sub_queries,
            executed_sub_queries: result.executed_sub_queries,
            succeeded_sub_queries: result.succeeded_sub_queries,
            sub_query_cache_hits: result.sub_query_cache_hits,
            from_cache: result.from_cache,
            relation_epoch,
            relation_stale,
            sub_query_stats: convert_sub_query_stats(result.sub_query_stats),
            stages: convert_query_stages(result.stages),
        })
    }
}
