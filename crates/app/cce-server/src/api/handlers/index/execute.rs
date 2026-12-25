//! Index result mapping.
//!
//! Full-index execution is triggered through the project-scoped endpoint;
//! this module only maps the engine result onto the wire response.

pub use cce_server_shared::services::index::index_response_from_result;

#[cfg(test)]
mod tests {
    use super::*;
    use cce_orchestrator::IndexResult;

    #[test]
    fn test_index_response_from_result() {
        let result = IndexResult {
            total_files: 10,
            indexed_files: 9,
            failed_files: 1,
            total_entities: 100,
            total_relations: 50,
            total_vectors: 150,
            elapsed_ms: 1000,
            ..Default::default()
        };

        let response = index_response_from_result(result, 7);
        assert_eq!(response.project_id, 7);
        assert_eq!(response.files_scanned, 10);
        assert_eq!(response.files_indexed, 9);
        assert_eq!(response.failed_files, 1);
        assert_eq!(response.degraded_files, 0);
        assert_eq!(response.skipped_permanent, 0);
        assert!(!response.circuit_open);
    }

    #[test]
    fn test_index_response_carries_degradation_signals() {
        let result = IndexResult {
            total_files: 10,
            indexed_files: 8,
            failed_files: 1,
            degraded_files: 3,
            skipped_permanent: 2,
            circuit_open: true,
            ..Default::default()
        };

        let response = index_response_from_result(result, 7);
        assert_eq!(response.degraded_files, 3);
        assert_eq!(response.skipped_permanent, 2);
        assert!(response.circuit_open);
    }
}
