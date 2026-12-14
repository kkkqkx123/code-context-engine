use super::*;
use std::time::Duration;

#[test]
fn test_module_type_display() {
    assert_eq!(ModuleType::Relation.to_string(), "relation");
    assert_eq!(ModuleType::Summary.to_string(), "summary");
    assert_eq!(ModuleType::Embedding.to_string(), "embedding");
}

#[test]
fn test_module_update_state_is_terminal() {
    assert!(!ModuleUpdateState::Pending.is_terminal());
    assert!(!ModuleUpdateState::Updating.is_terminal());
    assert!(ModuleUpdateState::Success.is_terminal());
    assert!(!ModuleUpdateState::Failed.is_terminal());
    assert!(
        !ModuleUpdateState::Retrying {
            next_attempt: Utc::now()
        }
        .is_terminal()
    );
    assert!(ModuleUpdateState::DeadLetter.is_terminal());
}

#[test]
fn test_module_update_state_should_retry() {
    assert!(!ModuleUpdateState::Pending.should_retry());
    assert!(!ModuleUpdateState::Updating.should_retry());
    assert!(!ModuleUpdateState::Success.should_retry());
    assert!(ModuleUpdateState::Failed.should_retry());
    assert!(
        ModuleUpdateState::Retrying {
            next_attempt: Utc::now()
        }
        .should_retry()
    );
    assert!(!ModuleUpdateState::DeadLetter.should_retry());
}

#[test]
fn test_calculate_retry_delay() {
    // First retry: 5 seconds
    let delay1 = calculate_retry_delay(1);
    assert_eq!(delay1, Duration::from_secs(5));

    // Second retry: 10 seconds
    let delay2 = calculate_retry_delay(2);
    assert_eq!(delay2, Duration::from_secs(10));

    // Third retry: 20 seconds
    let delay3 = calculate_retry_delay(3);
    assert_eq!(delay3, Duration::from_secs(20));
}

#[test]
fn test_file_update_state_new() {
    let state = FileUpdateState::new("test.rs".to_string(), 1, FileChangeType::Added, 1);

    assert_eq!(state.file_path, "test.rs");
    assert_eq!(state.version, 1);
    assert_eq!(state.change_type, FileChangeType::Added);
    assert_eq!(state.module_states.len(), 5);

    // All modules should be pending
    for module in ModuleType::all() {
        let record = state.get_module_state(module);
        assert!(matches!(record.state, ModuleUpdateState::Pending));
        assert_eq!(record.retry_count, 0);
    }
}

#[test]
fn test_mark_module_success() {
    let mut state = FileUpdateState::new("test.rs".to_string(), 1, FileChangeType::Modified, 1);

    state.mark_module_success(ModuleType::Relation);

    let record = state.get_module_state(ModuleType::Relation);
    assert!(matches!(record.state, ModuleUpdateState::Success));
    assert!(record.last_attempt.is_some());
}

#[test]
fn test_mark_module_failed() {
    let mut state = FileUpdateState::new("test.rs".to_string(), 1, FileChangeType::Modified, 1);

    // First failure
    state.mark_module_failed(
        ModuleType::Summary,
        TrackerFailure::transient("API timeout"),
    );

    let record = state.get_module_state(ModuleType::Summary);
    assert_eq!(record.retry_count, 1);
    assert!(matches!(record.state, ModuleUpdateState::Retrying { .. }));
    assert_eq!(record.error_message.as_ref().unwrap(), "API timeout");

    // Second failure
    state.mark_module_failed(
        ModuleType::Summary,
        TrackerFailure::transient("API timeout again"),
    );
    let record = state.get_module_state(ModuleType::Summary);
    assert_eq!(record.retry_count, 2);
    assert!(matches!(record.state, ModuleUpdateState::Retrying { .. }));

    // Third failure - should enter dead letter
    state.mark_module_failed(
        ModuleType::Summary,
        TrackerFailure::transient("API timeout third"),
    );
    let record = state.get_module_state(ModuleType::Summary);
    assert_eq!(record.retry_count, 3);
    assert!(matches!(record.state, ModuleUpdateState::DeadLetter));

    // Fourth failure - should stay in dead letter
    state.mark_module_failed(
        ModuleType::Summary,
        TrackerFailure::transient("API timeout fourth"),
    );
    let record = state.get_module_state(ModuleType::Summary);
    assert_eq!(record.retry_count, 4);
    assert!(matches!(record.state, ModuleUpdateState::DeadLetter));
}

#[test]
fn test_permanent_failure_dead_letters_immediately() {
    let mut state = FileUpdateState::new("test.rs".to_string(), 1, FileChangeType::Modified, 1);

    state.mark_module_failed(
        ModuleType::Embedding,
        TrackerFailure {
            message: "Token limit exceeded: 9000 > 8192".to_string(),
            code: Some(TOKEN_LIMIT_ERROR_CODE.to_string()),
            retryable: false,
        },
    );

    let record = state.get_module_state(ModuleType::Embedding);
    assert_eq!(record.retry_count, 1);
    assert!(matches!(record.state, ModuleUpdateState::DeadLetter));
    assert_eq!(record.error_code.as_deref(), Some(TOKEN_LIMIT_ERROR_CODE));
}

#[test]
fn test_truncate_candidate_flow() {
    let mut state = FileUpdateState::new("test.rs".to_string(), 1, FileChangeType::Modified, 1);

    // Not a candidate while still pending
    assert!(
        !state
            .get_module_state(ModuleType::Embedding)
            .is_truncate_candidate()
    );

    // A token-limit dead letter becomes a candidate
    state.mark_module_failed(
        ModuleType::Embedding,
        TrackerFailure {
            message: "Token limit exceeded: 9000 > 8192".to_string(),
            code: Some(TOKEN_LIMIT_ERROR_CODE.to_string()),
            retryable: false,
        },
    );
    let record = state.get_module_state(ModuleType::Embedding);
    assert!(matches!(record.state, ModuleUpdateState::DeadLetter));
    assert!(record.is_truncate_candidate());

    // A dead letter from any other failure kind is never truncated:
    // it would destroy content without addressing the cause.
    let mut other = FileUpdateState::new("other.rs".to_string(), 1, FileChangeType::Modified, 1);
    other.mark_module_failed(
        ModuleType::Embedding,
        TrackerFailure::permanent("Authentication failed"),
    );
    assert!(
        !other
            .get_module_state(ModuleType::Embedding)
            .is_truncate_candidate()
    );

    // After a truncate-retry attempt it is no longer a candidate
    state.set_module_truncated(ModuleType::Embedding);
    assert!(
        !state
            .get_module_state(ModuleType::Embedding)
            .is_truncate_candidate()
    );

    // The markers survive serde round-trip (durable projection)
    let json = serde_json::to_string(&state).expect("serialize");
    let restored: FileUpdateState = serde_json::from_str(&json).expect("deserialize");
    let record = restored.get_module_state(ModuleType::Embedding);
    assert!(record.truncated);
    assert_eq!(record.error_code.as_deref(), Some(TOKEN_LIMIT_ERROR_CODE));
}

#[test]
fn test_all_success() {
    let mut state = FileUpdateState::new("test.rs".to_string(), 1, FileChangeType::Modified, 1);

    assert!(!state.all_success());

    state.mark_module_success(ModuleType::Relation);
    assert!(!state.all_success());

    state.mark_module_success(ModuleType::Summary);
    assert!(!state.all_success());

    state.mark_module_success(ModuleType::Embedding);
    assert!(!state.all_success());

    state.mark_module_success(ModuleType::Bm25);
    assert!(!state.all_success());

    state.mark_module_success(ModuleType::Export);
    assert!(state.all_success());
}

#[test]
fn test_has_failures() {
    let mut state = FileUpdateState::new("test.rs".to_string(), 1, FileChangeType::Modified, 1);

    assert!(!state.has_failures());

    state.mark_module_failed(ModuleType::Summary, TrackerFailure::transient("error"));
    assert!(state.has_failures());
}

#[test]
fn test_is_queryable() {
    let mut state = FileUpdateState::new("test.rs".to_string(), 1, FileChangeType::Modified, 1);

    // Initially not queryable (all pending)
    assert!(!state.is_queryable());

    // After one success, should be queryable
    state.mark_module_success(ModuleType::Relation);
    assert!(state.is_queryable());
}

#[test]
fn test_get_modules_to_retry() {
    let mut state = FileUpdateState::new("test.rs".to_string(), 1, FileChangeType::Modified, 1);

    // Initially no retries needed
    assert!(state.get_modules_to_retry().is_empty());

    // Mark as failed (should enter retrying state)
    state.mark_module_failed(ModuleType::Summary, TrackerFailure::transient("error"));

    let retries = state.get_modules_to_retry();
    assert_eq!(retries.len(), 1);
    assert_eq!(retries[0].0, ModuleType::Summary);
}

#[test]
fn test_update_stats() {
    let mut stats = UpdateStats {
        total_files: 10,
        ..Default::default()
    };
    stats.fully_updated = 5;
    stats.has_failures = 3;

    stats.module_success.insert(ModuleType::Relation, 8);
    stats.module_success.insert(ModuleType::Summary, 7);

    assert_eq!(stats.get_module_success(ModuleType::Relation), 8);
    assert_eq!(stats.get_module_success(ModuleType::Summary), 7);
    assert_eq!(stats.get_module_success(ModuleType::Embedding), 0);
}
