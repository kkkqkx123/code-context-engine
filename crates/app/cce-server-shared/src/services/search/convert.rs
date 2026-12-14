//! DTO conversions.

use cce_api::models::{QueryStageTimingsDto, SubQueryStatDto, SubQueryStatusDto};

pub(crate) fn convert_query_stages(
    stages: cce_orchestrator::QueryStageTimings,
) -> QueryStageTimingsDto {
    QueryStageTimingsDto {
        coordinator_ms: stages.coordinator_ms,
        filter_ms: stages.filter_ms,
        cache_key_ms: stages.cache_key_ms,
        rewrite_ms: stages.rewrite_ms,
        embedding_ms: stages.embedding_ms,
        embedding_provider_ms: stages.embedding_provider_ms,
        embedding_first_ms: stages.embedding_first_ms,
        embedding_overhead_ms: stages.embedding_overhead_ms,
        embedding_cache_hits: stages.embedding_cache_hits,
        vector_search_ms: stages.vector_search_ms,
        bm25_retrieval_ms: stages.bm25_retrieval_ms,
        fusion_ms: stages.fusion_ms,
        post_process_ms: stages.post_process_ms,
        response_render_ms: 0,
    }
}

/// Convert engine-side sub-query accounting into its wire shape.
///
/// Kept here (rather than in the transport) so the HTTP and MCP surfaces render
/// the same numbers from the same mapping.
pub(crate) fn convert_sub_query_stats(
    stats: Vec<cce_orchestrator::query::types::SubQueryStat>,
) -> Vec<SubQueryStatDto> {
    use cce_orchestrator::query::types::SubQueryStatus;

    stats
        .into_iter()
        .map(|stat| SubQueryStatDto {
            index: stat.index,
            text: stat.text,
            status: match stat.status {
                SubQueryStatus::Succeeded => SubQueryStatusDto::Succeeded,
                SubQueryStatus::Empty => SubQueryStatusDto::Empty,
                SubQueryStatus::Failed => SubQueryStatusDto::Failed,
                SubQueryStatus::TimedOut => SubQueryStatusDto::TimedOut,
            },
            candidates: stat.candidates,
            contributed: stat.contributed,
            elapsed_ms: stat.elapsed_ms,
            error: stat.error,
        })
        .collect()
}
