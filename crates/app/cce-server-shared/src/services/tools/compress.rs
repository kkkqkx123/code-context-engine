//! Compression tools.

use super::error::*;
use cce_orchestrator::{
    BatchCompressionRequest, CompressionRequest, CompressionResponse, CompressionRetrieval,
};

#[derive(Debug, Clone)]
pub struct CompressSpec {
    pub file_path: String,
    pub include_entities: bool,
    pub include_groups: bool,
}

/// Compress one file into its semantic representation.
pub async fn compress(spec: CompressSpec) -> Result<CompressionResponse, ToolsServiceError> {
    CompressionRetrieval::new()
        .with_semantic_renderer(std::sync::Arc::new(cce_export::PresentationConverter::new()))
        .compress(CompressionRequest {
            file_path: spec.file_path,
            include_entities: spec.include_entities,
            include_groups: spec.include_groups,
        })
        .await
        .map_err(|error| ToolsServiceError::Execution(error.to_string()))
}

/// Batch compression request.
#[derive(Debug, Clone)]
pub struct BatchCompressSpec {
    pub file_paths: Vec<String>,
    pub include_entities: bool,
    pub include_groups: bool,
    pub max_concurrency: usize,
}

/// Compress several files, reporting per-file successes and failures.
pub async fn compress_batch(spec: BatchCompressSpec) -> cce_orchestrator::BatchCompressionResponse {
    CompressionRetrieval::new()
        .with_semantic_renderer(std::sync::Arc::new(cce_export::PresentationConverter::new()))
        .compress_batch(BatchCompressionRequest {
            file_paths: spec.file_paths,
            include_entities: spec.include_entities,
            include_groups: spec.include_groups,
            max_concurrency: spec.max_concurrency,
        })
        .await
}
