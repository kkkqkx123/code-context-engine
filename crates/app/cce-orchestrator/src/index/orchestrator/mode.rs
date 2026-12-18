//! Output mode, scan options and state accessors.

use super::*;

use cce_scanner::ScanOptions;
use cce_types::OutputMode;

use crate::error::OrchestratorError;
use crate::index::options::IndexOptions;
use crate::index_state::UpdateStateTracker;

impl IndexOrchestrator {
    ///
    /// At least one storage backend (vector or BM25) must be configured, or
    /// the NL exporter must be active (which implies Embedding text generation).
    /// Returns an error when no data path exists.
    pub(crate) fn determine_output_mode(
        &self,
        options: &IndexOptions,
    ) -> Result<OutputMode, OrchestratorError> {
        // Use requested mode (from options) rather than available mode (from storage clients).
        // If storage is requested but no client, warn and degrade gracefully.
        let has_vector = self.storage.has_vector();
        let has_bm25 = self.storage.has_bm25();

        let wants_vectors = options.store_vectors;
        let wants_bm25 = options.store_bm25;

        if wants_vectors && !has_vector {
            tracing::warn!(
                "store_vectors is true but no vector backend configured. \
                 Embeddings will be generated but not stored."
            );
        }
        if wants_bm25 && !has_bm25 {
            tracing::warn!(
                "store_bm25 is true but no BM25 client configured. \
                 BM25 indexes will not be built."
            );
        }

        // When NL exporter is configured, we must generate Embedding text
        // (BM25 text is keyword-optimized and unsuitable for export descriptions)
        if self.nl_exporter.is_some() {
            return Ok(if has_bm25 && wants_bm25 {
                OutputMode::Both
            } else {
                OutputMode::Embedding
            });
        }

        // Decide output mode based on what's requested and what's available.
        // Embedding mode is always available (just generate embeddings).
        match (has_vector && wants_vectors, has_bm25 && wants_bm25) {
            (true, true) => Ok(OutputMode::Both),
            (true, false) => Ok(OutputMode::Embedding),
            (false, true) => Ok(OutputMode::Bm25),
            (false, false) => {
                // No storage configured: generate embeddings only.
                // This is valid for benchmark data generation, testing without storage, etc.
                // Warn so a misconfigured production run cannot silently burn embedding
                // calls while nothing is queryable afterwards.
                tracing::warn!(
                    "No storage backend configured. Generating embeddings only (no storage)."
                );
                Ok(OutputMode::Embedding)
            }
        }
    }

    /// Build scan options from index options
    pub(crate) fn build_scan_options(&self, options: &IndexOptions) -> ScanOptions {
        let mut scan_options = options.to_scan_options();
        // Align the scan-retained-bytes budget with the wave byte
        // budget: at most one wave of source bytes stays resident
        // between scan and processing.
        scan_options.retained_bytes_budget = self.batch_config.scan_batch_bytes;
        scan_options
    }

    /// Get the state tracker for querying index state
    pub fn state_tracker(&self) -> &UpdateStateTracker {
        &self.state_tracker
    }

    /// Get current index state report
    pub async fn get_state_report(&self) -> crate::index_state::IndexStateReport {
        self.state_tracker.get_report().await
    }

    /// Check if indexing operation is complete
    pub async fn is_complete(&self) -> bool {
        self.state_tracker.all_complete().await
    }

    /// Get files that can be resumed (for resumable indexing)
    pub async fn get_resumable_files(&self) -> Vec<std::path::PathBuf> {
        self.state_tracker
            .get_resumable_files()
            .await
            .into_iter()
            .map(|s| std::path::PathBuf::from(s.file_path))
            .collect()
    }
}
