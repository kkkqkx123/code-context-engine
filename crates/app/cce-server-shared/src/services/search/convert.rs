//! DTO conversions.

use cce_api::models::{SubQueryStatDto, SubQueryStatusDto};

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
