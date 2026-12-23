//! Compression tools.

use std::collections::HashMap;

use super::error::*;
use super::file_io::{resolve_project_file, resolve_project_root};
use cce_orchestrator::{
    BatchCompressionRequest, CompressionRequest, CompressionResponse, CompressionRetrieval,
};

/// Maximum number of files accepted by one batch compression request.
pub const MAX_COMPRESS_BATCH_FILES: usize = 100;
/// Maximum configured concurrency for batch compression.
pub const MAX_COMPRESS_CONCURRENCY: usize = 16;

#[derive(Debug, Clone)]
pub struct CompressSpec {
    pub project_id: i64,
    /// Project-relative path to the source file.
    pub file_path: String,
    pub include_entities: bool,
    pub include_groups: bool,
}

fn retrieval() -> CompressionRetrieval {
    CompressionRetrieval::new()
        .with_semantic_renderer(std::sync::Arc::new(cce_export::PresentationConverter::new()))
}

fn to_absolute_str(path: std::path::PathBuf) -> String {
    path.to_string_lossy().into_owned()
}

/// Compress one project file into its semantic representation.
///
/// Paths are always resolved relative to the owning project's root with a
/// canonicalize containment check so neither traversal nor symlinks can read
/// files outside the project.
pub async fn compress(
    state: &crate::context::SharedContext,
    spec: CompressSpec,
) -> Result<CompressionResponse, ToolsServiceError> {
    let root = resolve_project_root(state, spec.project_id).await?;
    let resolved = resolve_project_file(&root, &spec.file_path).await?;
    let mut response = retrieval()
        .compress(CompressionRequest {
            file_path: to_absolute_str(resolved),
            include_entities: spec.include_entities,
            include_groups: spec.include_groups,
        })
        .await
        .map_err(|error| ToolsServiceError::Execution(error.to_string()))?;
    // Keep the wire path project-relative and free of server filesystem layout.
    response.file_path = spec.file_path;
    Ok(response)
}

/// Batch compression request.
#[derive(Debug, Clone)]
pub struct BatchCompressSpec {
    pub project_id: i64,
    /// Project-relative paths to the source files.
    pub file_paths: Vec<String>,
    pub include_entities: bool,
    pub include_groups: bool,
    pub max_concurrency: usize,
}

/// Batch compression result in neutral form before transport mapping.
pub struct BatchCompressView {
    pub successes: Vec<(String, CompressionResponse)>,
    pub failures: Vec<(String, ToolsServiceError)>,
}

/// Compress several project files, reporting per-file successes and failures.
///
/// Request-level failures (invalid project, empty or oversized batch, invalid
/// concurrency) fail the whole call; per-file path or compression failures are
/// returned in `failures` with a typed service error.
pub async fn compress_batch(
    state: &crate::context::SharedContext,
    spec: BatchCompressSpec,
) -> Result<BatchCompressView, ToolsServiceError> {
    let root = resolve_project_root(state, spec.project_id).await?;
    if spec.file_paths.is_empty() || spec.file_paths.len() > MAX_COMPRESS_BATCH_FILES {
        return Err(ToolsServiceError::InvalidInput(format!(
            "file_paths must contain between 1 and {MAX_COMPRESS_BATCH_FILES} entries"
        )));
    }
    if spec.max_concurrency == 0 || spec.max_concurrency > MAX_COMPRESS_CONCURRENCY {
        return Err(ToolsServiceError::InvalidInput(format!(
            "max_concurrency must be between 1 and {MAX_COMPRESS_CONCURRENCY}"
        )));
    }

    let mut resolved_paths = Vec::new();
    let mut absolute_to_relative = HashMap::new();
    let mut failures: Vec<(String, ToolsServiceError)> = Vec::new();
    for relative in &spec.file_paths {
        match resolve_project_file(&root, relative).await {
            Ok(absolute) => {
                let absolute_str = to_absolute_str(absolute);
                absolute_to_relative.insert(absolute_str.clone(), relative.clone());
                resolved_paths.push(absolute_str);
            }
            Err(error) => failures.push((relative.clone(), error)),
        }
    }

    let mut successes = Vec::new();
    if !resolved_paths.is_empty() {
        let batch = retrieval()
            .compress_batch(BatchCompressionRequest {
                file_paths: resolved_paths,
                include_entities: spec.include_entities,
                include_groups: spec.include_groups,
                max_concurrency: spec.max_concurrency,
            })
            .await;
        for (key, mut response) in batch.successes {
            let relative = absolute_to_relative
                .get(&key)
                .cloned()
                .unwrap_or_else(|| response.file_path.clone());
            response.file_path = relative.clone();
            successes.push((relative, response));
        }
        for (key, error) in batch.failures {
            let relative = absolute_to_relative.get(&key).cloned().unwrap_or(key);
            failures.push((relative, ToolsServiceError::Execution(error.to_string())));
        }
    }

    Ok(BatchCompressView {
        successes,
        failures,
    })
}
