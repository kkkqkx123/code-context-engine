//! Retry and id helpers.

use cce_llm::LlmError;
use cce_types::error::common::ErrorClassify;

pub(crate) fn source_id_from_metadata(metadata: Option<&str>) -> Option<i64> {
    metadata
        .and_then(|raw| serde_json::from_str::<std::collections::HashMap<String, String>>(raw).ok())
        .and_then(|map| {
            map.get("__source_entity_id")
                .and_then(|value| value.parse::<i64>().ok())
        })
}

/// Per-microbatch wall-clock budget used to derive the embedding stage
/// deadline when none is configured: the single-request HTTP timeout (30s)
/// multiplied by a factor covering the client's retry/backoff budget for
/// both the first pass and the deferred-retry pass.
pub(crate) const EMBEDDING_MICROBATCH_BUDGET_SECS: u64 = 600;

/// Whether an embedding failure should be retried rather than aborting the
/// whole batch pass: rate limits (429) and transient server errors (5xx) are
/// deferred, everything else is a hard failure.
pub(crate) fn is_retryable_llm_error(error: &LlmError) -> bool {
    error.is_retryable()
}
