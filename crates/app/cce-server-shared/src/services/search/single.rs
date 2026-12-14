//! Single query execution.

use super::convert::*;
use super::service::*;
use super::specs::*;
use std::time::Instant;

use cce_orchestrator::query::types::QueryConfigBuilder;

impl<'a> SearchService<'a> {
    pub async fn run_single(
        &self,
        project_id: i64,
        spec: SingleQuerySpec,
    ) -> Result<SearchOutcome, SearchServiceError> {
        let service_started = Instant::now();
        let entry = self.load_entry(project_id).await?;
        let fields = &spec.fields;
        let mut query_opts = QueryConfigBuilder::new(project_id)
            .build(&spec.query)
            .with_sources(spec.sources)
            .with_limit(fields.limit.unwrap_or(entry.config.search.result.limit));

        Self::merge_search_config(&mut query_opts.config, &entry);
        query_opts.config.result.limit = fields.limit.unwrap_or(entry.config.search.result.limit);
        if let Some(min_score) = fields.min_score {
            query_opts.config.result.min_score = min_score;
        }
        if let Some(enable_rerank) = fields.enable_rerank {
            query_opts = query_opts.with_enable_rerank(enable_rerank);
        }
        if let Some(max_candidates) = fields.rerank_max_candidates {
            query_opts.config.rerank.max_candidates = max_candidates;
        }
        if let Some(prefix) = &fields.directory_prefix {
            query_opts = query_opts.with_directory_prefix(prefix);
        }
        for content_type in &fields.exclude_content_types {
            query_opts = query_opts.add_exclude_content_type(*content_type);
        }
        if !fields.exclude_patterns.is_empty() {
            query_opts = query_opts.with_exclude_patterns(fields.exclude_patterns.clone());
        }
        if !fields.include_patterns.is_empty() {
            query_opts = query_opts.with_include_patterns(fields.include_patterns.clone());
        }
        if !fields.include_categories.is_empty() {
            query_opts = query_opts.with_include_categories(fields.include_categories.clone());
        }
        if !fields.exclude_categories.is_empty() {
            query_opts = query_opts.with_exclude_categories(fields.exclude_categories.clone());
        }
        query_opts = query_opts.with_query_intent(fields.query_intent);
        query_opts = self
            .apply_expansion(project_id, query_opts, &entry, fields.expand)
            .await;

        let coordinator = self.build_coordinator(project_id, &entry).await?;
        let coordinator_ms = service_started.elapsed().as_millis() as u64;
        let mut result = coordinator
            .search(&query_opts)
            .await
            .map_err(|error| SearchServiceError::Execution(error.to_string()))?;
        result.stages.coordinator_ms = coordinator_ms;
        let items = self.convert_items(project_id, result.items).await;
        let (relation_epoch, relation_stale) = self.relation_version(project_id).await;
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
