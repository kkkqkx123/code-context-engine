//! Per-batch processing for full index runs.
//!
//! The full-index batch loop drives deterministic batch boundaries from the
//! `FileIndexer`, processes each batch with path-aware output modes, persists
//! entities/vectors/BM25/summaries, and records progress. Processing a single
//! batch concurrently with bounded concurrency lives in `process_batch_with_mode`.

/// Split one manifest batch into processing waves bounded by source bytes.
///
/// A single oversized file always forms its own wave and is never split;
/// a zero budget disables splitting (one wave). Order is preserved so
/// downstream accumulation stays deterministic across waves.
mod deferred;
mod process;
mod result;
mod waves;

#[cfg(test)]
mod tests;

pub(crate) use waves::split_byte_waves;
