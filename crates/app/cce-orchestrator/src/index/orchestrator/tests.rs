use super::*;
use crate::index::orchestrator::state::MAX_INDEX_ERROR_DETAILS;
use cce_config::BatchConfig;

#[test]
fn test_orchestrator_creation() {
    let _orchestrator = IndexOrchestrator::new(1).expect("failed to create IndexOrchestrator");
}

#[test]
fn test_batch_config_presets() {
    let config = BatchConfig::small_project();
    assert!(config.scan_batch_size < 100);

    let config = BatchConfig::large_project();
    assert!(config.scan_batch_size > 100);
}

#[test]
fn capped_errors_keep_exact_total_past_the_cap() {
    let mut errors = CappedErrors::from_vec(vec!["early".to_string()]);
    assert_eq!(errors.total(), 1);
    assert_eq!(errors.overflow(), 0);
    for index in 0..(MAX_INDEX_ERROR_DETAILS + 50) {
        errors.push(format!("failure {index}"));
    }
    assert_eq!(errors.details().len(), MAX_INDEX_ERROR_DETAILS);
    assert_eq!(errors.overflow(), 51);
    assert_eq!(errors.total(), MAX_INDEX_ERROR_DETAILS + 51);
    assert!(!errors.is_empty());
}

#[test]
fn capped_errors_extend_counts_overflow_without_storing() {
    let mut errors = CappedErrors::default();
    errors.extend((0..(MAX_INDEX_ERROR_DETAILS + 7)).map(|i| format!("e{i}")));
    assert_eq!(errors.details().len(), MAX_INDEX_ERROR_DETAILS);
    assert_eq!(errors.overflow(), 7);
    assert_eq!(errors.total(), MAX_INDEX_ERROR_DETAILS + 7);
}

#[test]
fn capped_errors_from_vec_truncates_pre_context_excess() {
    let seed: Vec<String> = (0..(MAX_INDEX_ERROR_DETAILS + 3))
        .map(|i| format!("seed {i}"))
        .collect();
    let errors = CappedErrors::from_vec(seed);
    assert_eq!(errors.details().len(), MAX_INDEX_ERROR_DETAILS);
    assert_eq!(errors.overflow(), 3);
    assert_eq!(errors.total(), MAX_INDEX_ERROR_DETAILS + 3);
}
