//! Embedding/vector write path.
//!
//! Produces Qdrant points, SQLite chunk records and entity detail mappings
//! from embedding-path chunks, with checkpoints flushed in batches.

/// Identifiable error code for an embedding stage that exceeded its
/// wall-clock deadline (kept uncommitted for resume).
/// The canonical value lives with the error type so failure projections
/// preserve it; re-exported here for sibling and test use.
mod build;
mod helpers;
mod metrics;
mod reembed;
mod staging;
mod store;

#[cfg(test)]
mod tests;

pub(crate) use crate::error::EMBEDDING_STAGE_TIMEOUT_CODE;
pub(crate) use metrics::VectorStageCounters;
pub(crate) use staging::StagedVectorWrite;
