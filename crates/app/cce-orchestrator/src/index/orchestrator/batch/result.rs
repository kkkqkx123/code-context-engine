//! Batch result aggregation.

use cce_parser::ast_to_nl::chunker::ChunkedResult;
use cce_types::ParsedFile;

/// Result of processing a batch of files
#[derive(Default)]
pub(crate) struct BatchResult {
    pub(crate) parsed_files: Vec<ParsedFile>,
    pub(crate) processing_results: Vec<cce_parser::grouper::ProcessingResult>,
    pub(crate) chunks: Vec<ChunkedResult>,
    /// Files whose failure is transient and will be retried on resume.
    pub(crate) failed_files: Vec<String>,
    pub(crate) errors: Vec<String>,
    pub(crate) success_count: usize,
    /// Count of transient file failures only; permanent failures are tracked
    /// in `skipped_permanent` and never retried within the operation.
    pub(crate) failed_count: usize,
    /// Files whose failure is deterministic (unsupported language, drifted or
    /// undecodable content): the checkpoint boundary advances over them so a
    /// resume does not retry them without a re-scan.
    pub(crate) skipped_permanent: Vec<String>,
    /// Successfully processed files whose indexed content is missing or
    /// corrupted (lossy decode, or zero entities and zero chunks).
    pub(crate) degraded_files: usize,
    pub(crate) entity_count: usize,
}

impl BatchResult {
    /// Fold one processing wave into the manifest-batch accumulator.
    ///
    /// Waves share the manifest batch index and checkpoint scope, so
    /// their results merge commutatively; file order across waves is
    /// preserved because waves are processed in order.
    pub(crate) fn merge(&mut self, other: BatchResult) {
        self.parsed_files.extend(other.parsed_files);
        self.processing_results.extend(other.processing_results);
        self.chunks.extend(other.chunks);
        self.failed_files.extend(other.failed_files);
        self.errors.extend(other.errors);
        self.skipped_permanent.extend(other.skipped_permanent);
        self.failed_count += other.failed_count;
        self.success_count += other.success_count;
        self.degraded_files += other.degraded_files;
        self.entity_count += other.entity_count;
    }
}

/// How the batch loop should react after finishing one batch.
///
/// Batch-level infrastructure errors (a nonzero `new_errors` pushed by entity/
/// vector/BM25 storage) outrank file-level failures: every remaining
/// batch would hit the same fault, so the loop stops and stays resumable.
/// Transient file-level failures only affect their own files, so later batches
/// keep going. Permanent file failures are short-circuited at collection time
/// and do not appear here: advancing the boundary past them is intentional.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum BatchAction {
    Stop,
    Continue,
    Proceed,
}

pub(crate) fn classify_batch_action(new_errors: usize, failed_count: usize) -> BatchAction {
    if new_errors > 0 {
        BatchAction::Stop
    } else if failed_count > 0 {
        BatchAction::Continue
    } else {
        BatchAction::Proceed
    }
}
