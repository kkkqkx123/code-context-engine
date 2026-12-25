//! Shared index-response mapping for the HTTP and MCP surfaces.

use cce_api::models::IndexResponse;
use cce_orchestrator::IndexResult;

/// Map one engine index result onto the wire response for its project.
pub fn index_response_from_result(result: IndexResult, project_id: i64) -> IndexResponse {
    let has_errors = !result.errors().is_empty();
    IndexResponse {
        project_id,
        files_scanned: result.total_files,
        files_indexed: result.indexed_files,
        failed_files: result.failed_files,
        degraded_files: result.degraded_files,
        skipped_permanent: result.skipped_permanent,
        circuit_open: result.circuit_open,
        total_entities: result.total_entities,
        total_relations: result.total_relations,
        total_vectors: result.total_vectors,
        elapsed_ms: result.elapsed_ms,
        message: if !has_errors {
            format!(
                "Indexing completed, a total of {} files were processed, {} entities were extracted, and {} relationships were identified.",
                result.indexed_files, result.total_entities, result.total_relations
            )
        } else {
            format!(
                "The indexing process is complete. {} files were successful, and {} files failed.",
                result.indexed_files, result.failed_files
            )
        },
        errors: result.errors().to_vec(),
    }
}
