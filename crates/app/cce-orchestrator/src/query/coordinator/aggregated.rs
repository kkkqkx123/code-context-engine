//! Aggregated search.

use super::scores::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::super::aggregation::{
    aggregate_dedup_key, align_sub_query_scores, post_processing_reserve_ms, validate_plan,
};
use super::super::cache::CacheKey;
use super::super::error::{QueryError, Result};
use super::super::types::{
    AggregatedQueryOptions, QueryOptions, QueryResult, QueryStageTimings, SearchSources, SubQuery,
    SubQueryStat, SubQueryStatus,
};
use crate::query::coordinator::QueryCoordinator;

impl QueryCoordinator {
    /// Runs sub-queries concurrently against one shared epoch view and
    /// merges the results, deduplicating by entity ID and sorting by score.
    /// Each sub-query's weight must be in `(0, 1]` so all contributions stay
    /// in the same score domain as the global threshold. A failed sub-query
    /// does not abort a partially successful search; its text is reported in
    /// [`QueryResult::failed_sub_queries`]. When every sub-query fails the
    /// request itself fails.
    pub async fn search_aggregated(
        &self,
        agg_options: &AggregatedQueryOptions,
    ) -> Result<QueryResult> {
        let start = std::time::Instant::now();
        let view = self
            .searcher
            .load_query_filter(agg_options.project_id)
            .await?;
        let planned_sub_queries = agg_options.sub_queries.len();
        // Shape, weight and feasibility checks live in the aggregation module so
        // the HTTP surface, the engine and the CLI cannot drift apart. The rule
        // that rejects weights below the result threshold needs the effective
        // project config, which only reaches the engine here.
        validate_plan(
            &agg_options.sub_queries,
            agg_options.global_config.result.min_score,
            agg_options.global_config.aggregation.score_strategy,
        )
        .map_err(|message| QueryError::invalid(&message))?;

        let sub_queries = normalize_sub_queries(&agg_options.sub_queries);
        let executed_sub_queries = sub_queries.len();
        let mut planned_options = agg_options.clone();
        planned_options.sub_queries = sub_queries.clone();
        if cce_utils::text::is_blank(&planned_options.original_query) {
            planned_options.original_query = sub_queries
                .iter()
                .map(|sub| sub.text.as_str())
                .collect::<Vec<_>>()
                .join(" + ");
        }

        // Build every sub-query's options up front so the shared filters and
        // config are decomposed in one place (see `build_sub_query_options`).
        // Sub-queries run with the business threshold disabled and an inflated
        // limit; weighting happens before the single global threshold so the
        // weight decides ranking instead of threshold luck.
        let sub_options: Vec<QueryOptions> = sub_queries
            .iter()
            .map(|sub_query| self.build_sub_query_options(&planned_options, sub_query))
            .collect();
        let merge_options = self.build_merge_query_options(&planned_options);

        // The merged union is cached under the aggregated key, which covers
        // normalized sub-query identities, weights, the rerank context and
        // the relation snapshot. Sub-queries keep their own single-query
        // entries underneath; the aggregated key differs from every
        // sub-query key, so the nested single-flight guards never re-enter.
        let key = CacheKey::for_aggregated(planned_options.project_id, &view, &planned_options);
        let timeout_ms = planned_options.global_config.timeout_ms;
        // Absolute deadline of the whole request. Sub-queries stop earlier by
        // the post-merge reserve so the merge, rerank and expansion still have
        // a budget: a slow recall then yields a partial answer instead of the
        // request-level deadline firing mid-merge and discarding everything the
        // surviving sub-queries already produced.
        let deadline =
            tokio::time::Instant::now() + std::time::Duration::from_millis(timeout_ms.max(1));
        let sub_query_deadline = deadline
            .checked_sub(std::time::Duration::from_millis(
                post_processing_reserve_ms(timeout_ms),
            ))
            .unwrap_or(deadline);
        let aggregated = self.cache.get_or_compute(key, || async move {
            // Execute sub-queries concurrently, bounded by a semaphore: the results
            // stay aligned with the sub-query order (`join_all` preserves input
            // order), so the merged output is deterministic regardless of which
            // sub-query finishes first.
            let semaphore = Arc::new(tokio::sync::Semaphore::new(
                Self::AGGREGATED_SUB_QUERY_CONCURRENCY,
            ));
            let attempts: Vec<_> = sub_options
                .into_iter()
                .map(|options| {
                    let semaphore = semaphore.clone();
                    let view = view.clone();
                    async move {
                        // The semaphore is never closed, so acquire cannot fail.
                        let _permit = semaphore
                            .acquire_owned()
                            .await
                            .expect("aggregated search semaphore closed");
                        let started = std::time::Instant::now();
                        let outcome = tokio::time::timeout_at(
                            sub_query_deadline,
                            self.search_sub_query_with_view(&options, &view),
                        )
                        .await;
                        (outcome, started.elapsed().as_millis() as u64)
                    }
                })
                .collect();
            let attempts = futures::future::join_all(attempts).await;

            let mut all_results: Vec<(usize, crate::query::types::SearchResult)> = Vec::new();
            let mut sources_used: Vec<String> = Vec::new();
            let mut failed_sub_queries: Vec<String> = Vec::new();
            let mut aggregate_stages = QueryStageTimings::default();
            let mut sub_query_cache_hits = 0;
            let mut succeeded_sub_queries = 0;
            let mut stats: Vec<SubQueryStat> = Vec::with_capacity(executed_sub_queries);

            for (sub_index, (sub_query, (attempt, elapsed_ms))) in
                sub_queries.iter().zip(attempts).enumerate()
            {
                let mut stat = SubQueryStat {
                    index: sub_index,
                    text: sub_query.text.clone(),
                    status: SubQueryStatus::Succeeded,
                    candidates: 0,
                    contributed: 0,
                    elapsed_ms,
                    error: None,
                };
                match attempt {
                    Ok(Ok(mut result)) => {
                        aggregate_stages.embedding_ms =
                            aggregate_stages.embedding_ms.saturating_add(result.stages.embedding_ms);
                        aggregate_stages.embedding_first_ms = aggregate_stages
                            .embedding_first_ms
                            .max(result.stages.embedding_first_ms);
                        aggregate_stages.embedding_cache_hits = aggregate_stages
                            .embedding_cache_hits
                            .saturating_add(result.stages.embedding_cache_hits);
                        aggregate_stages.vector_search_ms = aggregate_stages
                            .vector_search_ms
                            .saturating_add(result.stages.vector_search_ms);
                        aggregate_stages.bm25_retrieval_ms = aggregate_stages
                            .bm25_retrieval_ms
                            .saturating_add(result.stages.bm25_retrieval_ms);
                        aggregate_stages.fusion_ms =
                            aggregate_stages.fusion_ms.saturating_add(result.stages.fusion_ms);
                        aggregate_stages.post_process_ms = aggregate_stages
                            .post_process_ms
                            .saturating_add(result.stages.post_process_ms);
                        if result.from_cache {
                            sub_query_cache_hits += 1;
                        }
                        for source in &result.sources {
                            if !sources_used.contains(source) {
                                sources_used.push(source.clone());
                            }
                        }
                        stat.candidates = result.items.len();
                        if result.items.is_empty() {
                            // A sub-query that recalled nothing contributes
                            // nothing; reporting it as succeeded would hide a
                            // dead intent behind a healthy counter.
                            stat.status = SubQueryStatus::Empty;
                            stats.push(stat);
                            continue;
                        }
                        succeeded_sub_queries += 1;
                        // Recall normalizes a single-path list (head 1.0) but
                        // leaves a hybrid list carrying the weighted fusion sum
                        // (head at the path weight), so align every list to a
                        // shared ceiling before weights and merging apply.
                        align_sub_query_scores(&mut result.items);
                        let weight = sub_query.weight;
                        for item in &mut result.items {
                            item.score = sanitize_aggregate_score(item.score * weight);
                            item.original_score = item.score;
                        }
                        all_results.extend(result.items.into_iter().map(|item| (sub_index, item)));
                        stats.push(stat);
                    }
                    Ok(Err(e)) => {
                        tracing::warn!(
                            query = %sub_query.text,
                            error = %e,
                            "Sub-query failed in aggregated search"
                        );
                        stat.status = SubQueryStatus::Failed;
                        stat.error = Some(e.to_string());
                        failed_sub_queries.push(sub_query.text.clone());
                        stats.push(stat);
                    }
                    Err(_elapsed) => {
                        // The request keeps its partial answer: a deadline hit
                        // by one sub-query is the same degradation as a failed
                        // sub-query, not a reason to discard the merge.
                        tracing::warn!(
                            query = %sub_query.text,
                            elapsed_ms,
                            timeout_ms,
                            "Sub-query hit the aggregated deadline, returning partial results"
                        );
                        stat.status = SubQueryStatus::TimedOut;
                        stat.error = Some(format!(
                            "sub-query deadline reached after {elapsed_ms} ms (request budget {timeout_ms} ms)"
                        ));
                        failed_sub_queries.push(sub_query.text.clone());
                        stats.push(stat);
                    }
                }
            }

            if failed_sub_queries.len() == executed_sub_queries {
                return Err(QueryError::InvalidQuery(format!(
                    "all {executed_sub_queries} sub-queries failed or timed out: {}",
                    failed_sub_queries.join("; ")
                )));
            }

            // Merge by unified key (alignment key, else content weak key).
            // Chunk grouping is on by default; it keeps one entry per physical
            // chunk inside a sub-query but picks the highest-scoring entity as
            // the representative, so the same chunk can arrive under different
            // entity ids from different sub-queries. Keying on the chunk in that
            // case keeps one entry per body instead of repeating it.
            let strategy = planned_options.global_config.aggregation.score_strategy;
            let group_by_chunk = planned_options.global_config.fusion.dedup_by_chunk;
            let mut dedup: HashMap<String, crate::query::types::SearchResult> = HashMap::new();
            // Strongest single contribution per key; the entry carrying it
            // stays the representative so content and metadata come from
            // the sub-query that scored it highest.
            let mut best_contribution: HashMap<String, f32> = HashMap::new();
            let mut contributors: HashMap<String, HashSet<usize>> = HashMap::new();
            let mut unkeyed: Vec<crate::query::types::SearchResult> = Vec::new();
            for (sub_index, mut item) in all_results {
                let Some(key) = aggregate_dedup_key(&item, group_by_chunk) else {
                    item.contributing_sub_queries = 1;
                    unkeyed.push(item);
                    continue;
                };
                contributors
                    .entry(key.clone())
                    .or_default()
                    .insert(sub_index);
                let contribution_count = contributors.get(&key).map_or(1, HashSet::len);
                match dedup.get_mut(&key) {
                    Some(existing) => {
                        let combined =
                            combine_aggregate_scores(existing.score, item.score, strategy);
                        let is_stronger =
                            item.score > best_contribution.get(&key).copied().unwrap_or(f32::MIN);
                        if is_stronger {
                            let mut replacement = item.clone();
                            replacement.score = combined;
                            replacement.original_score = combined;
                            replacement.contributing_sub_queries = contribution_count;
                            merge_sources(&mut replacement, existing);
                            *existing = replacement;
                            best_contribution.insert(key, item.score);
                        } else {
                            existing.score = combined;
                            existing.original_score = combined;
                            existing.contributing_sub_queries = contribution_count;
                            merge_sources(existing, &item);
                        }
                    }
                    None => {
                        best_contribution.insert(key.clone(), item.score);
                        item.contributing_sub_queries = contribution_count;
                        dedup.insert(key, item);
                    }
                }
            }

            let merged: Vec<crate::query::types::SearchResult> = dedup.into_values().collect();
            let mut merged = {
                let mut combined = merged;
                combined.extend(unkeyed);
                combined
            };

            // Bodies are read once, here, for the merged representatives
            // only: sub-query recall stayed content-free and candidates
            // that lost their dedup key never pay a chunk read.
            self.searcher
                .enrich_merged_results(&mut merged, &merge_options, &view)
                .await;

            // Rerank and result filters run once on the cross-query union.
            // Sub-queries only contribute candidates, so their scores stay
            // comparable when the global ranker observes one merged list.
            merged = self.searcher.rerank_results(merged, &merge_options).await?;

            let min_score = planned_options.global_config.result.min_score;
            if min_score > 0.0 {
                merged.retain(|item| item.score >= min_score);
            }
            merged.sort_by(|a, b| a.cmp_score_desc_then_stable(b));
            // Same near-tie rule as the single-query path: a full body outranks
            // a file-and-range reference when their scores are within tolerance,
            // so both endpoints order an equal-score pair identically.
            merged = crate::query::searcher::post_processing::demote_references_for_sort(merged);

            let limit = planned_options.global_config.result.limit;
            if merged.len() > limit {
                merged.truncate(limit);
            }

            // Attribution runs on the final cut: a candidate only counts as
            // contributed when it survives the merge, the threshold and the
            // limit, which is what separates a productive sub-query from one
            // that recalls a lot and loses every key to a stronger neighbour.
            for item in &merged {
                let Some(key) = aggregate_dedup_key(item, group_by_chunk) else {
                    continue;
                };
                let Some(indices) = contributors.get(&key) else {
                    continue;
                };
                for index in indices {
                    if let Some(stat) = stats.iter_mut().find(|stat| stat.index == *index) {
                        stat.contributed += 1;
                    }
                }
            }

            // A sub-query that recalled candidates and still placed none is the
            // silent cost this accounting exists to surface: it paid for
            // embedding and recall, then lost every merge key to a stronger
            // neighbour. Failures and empty recalls already log on their own.
            for stat in stats
                .iter()
                .filter(|stat| stat.status == SubQueryStatus::Succeeded && stat.is_wasted())
            {
                tracing::warn!(
                    index = stat.index,
                    query = %stat.text,
                    candidates = stat.candidates,
                    elapsed_ms = stat.elapsed_ms,
                    "Sub-query recalled candidates but contributed no final hit"
                );
            }

            // Relation expansion runs once on the merged hits so budget,
            // shared dedup and single wrapping observe the final Top-N.
            if let Some(resolver) = planned_options.neighbour_resolver.as_ref()
                && planned_options.global_config.annotation.expansion_enabled {
                    let mut annotation_config =
                        planned_options.global_config.annotation.clone();
                    if let Some(estimator) = &self.searcher.annotation_token_estimator {
                        annotation_config
                            .set_token_estimator(std::sync::Arc::clone(estimator));
                    }
                    crate::query::expansion::annotate_hits_with_resolver(
                        resolver,
                        &mut merged,
                        &annotation_config,
                    )
                    .await;
                }

            let total = merged.len();
            let cacheable = failed_sub_queries.is_empty();

            Ok(QueryResult {
                items: merged,
                total,
                elapsed_ms: 0,
                sources: sources_used,
                planned_sub_queries,
                executed_sub_queries,
                succeeded_sub_queries,
                sub_query_cache_hits,
                failed_sub_queries,
                sub_query_stats: stats,
                cacheable,
                from_cache: false,
                stages: aggregate_stages,
            })
        });

        let timeout = std::time::Duration::from_millis(timeout_ms);
        let mut aggregated = match tokio::time::timeout(timeout, aggregated).await {
            Ok(result) => result?,
            Err(_) => return Err(QueryError::Timeout { timeout_ms }),
        };
        aggregated.elapsed_ms = start.elapsed().as_millis() as u64;
        if aggregated.from_cache {
            // Nothing ran for this request: no sub-query executed, contributed
            // or hit its own cache entry. The per-sub-query accounting belongs
            // to the run that produced the entry, so it is dropped together
            // with the counters instead of describing work this call did not do.
            aggregated.executed_sub_queries = 0;
            aggregated.succeeded_sub_queries = 0;
            aggregated.sub_query_cache_hits = 0;
            aggregated.sub_query_stats.clear();
        }
        Ok(aggregated)
    }

    /// Decompose one sub-query's options out of the aggregated options.
    ///
    /// Centralizes the field mapping so the aggregated and per-sub-query
    /// option surfaces stay in sync: global filters/config/patterns are shared,
    /// the query text and sources come from the sub-query itself, and source
    /// content is always requested for aggregated results.
    /// Sub-queries run without annotation, reranking or result filters;
    /// those stages apply once to the merged list in search_aggregated.
    pub(crate) fn build_sub_query_options(
        &self,
        agg_options: &AggregatedQueryOptions,
        sub_query: &SubQuery,
    ) -> QueryOptions {
        let filters = agg_options.filters.as_ref();
        let mut config = agg_options.global_config.clone();
        config.annotation.enable_annotation = false;
        config.annotation.expansion_enabled = false;
        // Threshold-free sub-queries with inflated limit: the merged list
        // applies the single global threshold after weighting. The per-query
        // cap bounds the worst-case recall cost when many sub-queries run.
        config.result.min_score = 0.0;
        let inflated = agg_options
            .global_config
            .result
            .limit
            .saturating_mul(agg_options.sub_queries.len().max(1))
            .max(agg_options.global_config.result.limit);
        config.result.limit = inflated.clamp(10, Self::MAX_SUBQUERY_LIMIT);
        QueryOptions {
            query: sub_query.text.clone(),
            project_id: agg_options.project_id,
            sources: sub_query.sources,
            config,
            directory_prefix: filters.and_then(|f| f.directory_prefix.clone()),
            exclude_content_types: filters.map_or(Vec::new(), |f| f.exclude_content_types.clone()),
            include_categories: filters.map_or(Vec::new(), |f| f.include_categories.clone()),
            exclude_categories: filters.map_or(Vec::new(), |f| f.exclude_categories.clone()),
            exclude_patterns: agg_options.exclude_patterns.clone(),
            include_patterns: agg_options.include_patterns.clone(),
            with_source: false,
            query_intent: agg_options.query_intent,
            enable_rerank: Some(false),
            enable_result_filter: Some(false),
            neighbour_resolver: None,
        }
    }

    /// Build the single query context used for merged-list ranking.
    pub(crate) fn build_merge_query_options(
        &self,
        agg_options: &AggregatedQueryOptions,
    ) -> QueryOptions {
        let filters = agg_options.filters.as_ref();
        let query = if cce_utils::text::is_blank(&agg_options.original_query) {
            agg_options
                .sub_queries
                .first()
                .map_or_else(String::new, |sub| sub.text.clone())
        } else {
            agg_options.original_query.clone()
        };
        QueryOptions {
            query,
            project_id: agg_options.project_id,
            sources: agg_options
                .sub_queries
                .first()
                .map_or_else(SearchSources::default, |sub| sub.sources),
            config: agg_options.global_config.clone(),
            directory_prefix: filters.and_then(|f| f.directory_prefix.clone()),
            exclude_content_types: filters.map_or(Vec::new(), |f| f.exclude_content_types.clone()),
            include_categories: filters.map_or(Vec::new(), |f| f.include_categories.clone()),
            exclude_categories: filters.map_or(Vec::new(), |f| f.exclude_categories.clone()),
            exclude_patterns: agg_options.exclude_patterns.clone(),
            include_patterns: agg_options.include_patterns.clone(),
            with_source: true,
            query_intent: agg_options.query_intent,
            enable_rerank: agg_options.enable_rerank,
            enable_result_filter: agg_options.enable_result_filter,
            neighbour_resolver: None,
        }
    }
}
