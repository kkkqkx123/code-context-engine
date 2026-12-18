use super::*;
use std::path::PathBuf;

#[test]
fn test_compute_file_list_hash() {
    let file1 = FileEntry {
        path: PathBuf::from("/a.rs"),
        relative_path: PathBuf::from("a.rs"),
        size: 100,
        modified: chrono::Utc::now(),
        content_hash: None,
        language_info: None,
    };
    let file2 = FileEntry {
        path: PathBuf::from("/b.rs"),
        relative_path: PathBuf::from("b.rs"),
        size: 200,
        modified: chrono::Utc::now(),
        content_hash: None,
        language_info: None,
    };

    let files = vec![file1.clone(), file2.clone()];
    let hash1 = FileIndexer::compute_file_list_hash(&files);

    // Same order should produce same hash
    let files2 = vec![file1, file2];
    let hash2 = FileIndexer::compute_file_list_hash(&files2);

    assert_eq!(hash1, hash2);
}

#[test]
fn test_file_list_hash_order_matters() {
    let file1 = FileEntry {
        path: PathBuf::from("/a.rs"),
        relative_path: PathBuf::from("a.rs"),
        size: 100,
        modified: chrono::Utc::now(),
        content_hash: None,
        language_info: None,
    };
    let file2 = FileEntry {
        path: PathBuf::from("/b.rs"),
        relative_path: PathBuf::from("b.rs"),
        size: 200,
        modified: chrono::Utc::now(),
        content_hash: None,
        language_info: None,
    };

    let files1 = vec![file1.clone(), file2.clone()];
    let hash1 = FileIndexer::compute_file_list_hash(&files1);

    // Reversed order should produce different hash
    let files2 = vec![file2, file1];
    let hash2 = FileIndexer::compute_file_list_hash(&files2);

    assert_ne!(hash1, hash2);
}

#[test]
fn test_recovery_validation_rejects_different_root() {
    let checkpoint = CheckpointRecord {
        id: None,
        project_id: 1,
        operation_id: "full-test".to_string(),
        operation_type: OperationKind::FullIndex.to_string(),
        root_dir: "/project-a".to_string(),
        total_files: 0,
        batch_size: 10,
        current_batch_index: 0,
        current_phase: "Scanning".to_string(),
        file_list_hash: Some("empty".to_string()),
        created_at: String::new(),
        updated_at: String::new(),
        last_error: None,
        failure_count: 0,
        status: CheckpointStatus::InProgress,
        active_flag: false,
        priority: 3,
        last_heartbeat: None,
        failed_at: None,
    };

    let result = FileIndexer::validate_existing_checkpoint(
        &checkpoint,
        0,
        "empty",
        10,
        Path::new("/project-b"),
    );

    let error = result.expect_err("A checkpoint from another root must be rejected");
    assert!(error.reason().contains("Root directory mismatch"));
}

// -----------------------------------------------------------------------
// validate_checkpoint: file_list_hash + batch boundary validation
// -----------------------------------------------------------------------

fn test_file_entry(path: &str) -> FileEntry {
    FileEntry {
        path: PathBuf::from(path),
        relative_path: PathBuf::from(path.trim_start_matches('/')),
        size: 100,
        modified: chrono::Utc::now(),
        content_hash: None,
        language_info: None,
    }
}

fn test_indexer_with_hash(
    files: &[FileEntry],
    file_list_hash: &str,
) -> (FileIndexer, tempfile::TempDir) {
    let temp = tempfile::tempdir().expect("temp dir");
    let store = ScanFileStore::new(temp.path(), "full-test").expect("manifest must open");
    store.append_batch(files).expect("append must succeed");
    store.sort_by_path().expect("sort must succeed");
    (
        FileIndexer {
            store,
            file_list_hash: file_list_hash.to_string(),
            checkpoint: CheckpointRecord {
                id: None,
                project_id: 1,
                operation_id: "full-test".to_string(),
                operation_type: OperationKind::FullIndex.to_string(),
                root_dir: "/project-a".to_string(),
                total_files: files.len() as u32,
                batch_size: 2,
                current_batch_index: 1,
                current_phase: "Scanning".to_string(),
                file_list_hash: Some(file_list_hash.to_string()),
                created_at: String::new(),
                updated_at: String::new(),
                last_error: None,
                failure_count: 0,
                status: CheckpointStatus::InProgress,
                active_flag: false,
                priority: 3,
                last_heartbeat: None,
                failed_at: None,
            },
            scan_failures: Vec::new(),
            retained_bytes: Arc::new(RetainedBytes::new(0)),
        },
        temp,
    )
}

fn test_checkpoint_record(
    current_batch_index: u32,
    file_list_hash: &str,
    total_files: u32,
) -> CheckpointRecord {
    CheckpointRecord {
        id: None,
        project_id: 1,
        operation_id: "full-test".to_string(),
        operation_type: OperationKind::FullIndex.to_string(),
        root_dir: "/project-a".to_string(),
        total_files,
        batch_size: 2,
        current_batch_index,
        current_phase: "Parsing".to_string(),
        file_list_hash: Some(file_list_hash.to_string()),
        created_at: String::new(),
        updated_at: String::new(),
        last_error: None,
        failure_count: 0,
        status: CheckpointStatus::InProgress,
        active_flag: false,
        priority: 3,
        last_heartbeat: None,
        failed_at: None,
    }
}

fn test_batch_record(batch_index: u32, first: &str, last: &str) -> BatchCheckpointRecord {
    BatchCheckpointRecord {
        id: None,
        operation_id: "full-test".to_string(),
        batch_index,
        first_file: first.to_string(),
        last_file: last.to_string(),
        file_count: 2,
        processed_files: 0,
        failed_files: 0,
        entities_extracted: 0,
        relations_found: 0,
        chunks_generated: 0,
        vectors_stored: 0,
        start_time: String::new(),
        end_time: None,
        duration_ms: None,
        created_at: String::new(),
        updated_at: String::new(),
    }
}

#[test]
fn test_validate_checkpoint_rejects_hash_mismatch() {
    let files = vec![test_file_entry("/a.rs"), test_file_entry("/b.rs")];
    let (indexer, _temp) = test_indexer_with_hash(&files, "current-hash");
    let checkpoint = test_checkpoint_record(1, "stale-hash", files.len() as u32);
    let boundaries = vec![test_batch_record(1, "/a.rs", "/b.rs")];

    let error = indexer
        .validate_checkpoint(&checkpoint, &boundaries)
        .expect_err("A checkpoint with a stale file list hash must be rejected");
    assert!(error.contains("File list hash mismatch"));
}

#[test]
fn test_validate_checkpoint_accepts_matching_boundary() {
    let files = vec![
        test_file_entry("/a.rs"),
        test_file_entry("/b.rs"),
        test_file_entry("/c.rs"),
        test_file_entry("/d.rs"),
    ];
    let (indexer, _temp) = test_indexer_with_hash(&files, "current-hash");
    let checkpoint = test_checkpoint_record(1, "current-hash", files.len() as u32);
    // Batch 1 (the resume start) is [c.rs, d.rs] with batch_size 2
    let boundaries = vec![test_batch_record(1, "/c.rs", "/d.rs")];

    indexer
        .validate_checkpoint(&checkpoint, &boundaries)
        .expect("Matching start-batch boundary must validate");
}

#[test]
fn test_validate_checkpoint_falls_back_to_previous_boundary() {
    let files = vec![
        test_file_entry("/a.rs"),
        test_file_entry("/b.rs"),
        test_file_entry("/c.rs"),
        test_file_entry("/d.rs"),
    ];
    let (indexer, _temp) = test_indexer_with_hash(&files, "current-hash");
    let checkpoint = test_checkpoint_record(1, "current-hash", files.len() as u32);
    // The start batch carries a stale boundary (file set changed while
    // keeping the same count); the completed predecessor batch [a.rs, b.rs]
    // still matches, so recovery is safe.
    let boundaries = vec![
        test_batch_record(1, "/x.rs", "/y.rs"),
        test_batch_record(0, "/a.rs", "/b.rs"),
    ];

    indexer
        .validate_checkpoint(&checkpoint, &boundaries)
        .expect("Fallback to the previous completed batch boundary must validate");
}

#[test]
fn test_validate_checkpoint_rejects_drifted_boundaries() {
    let files = vec![
        test_file_entry("/a.rs"),
        test_file_entry("/b.rs"),
        test_file_entry("/c.rs"),
        test_file_entry("/d.rs"),
    ];
    let (indexer, _temp) = test_indexer_with_hash(&files, "current-hash");
    let checkpoint = test_checkpoint_record(1, "current-hash", files.len() as u32);
    // Neither the start batch nor its predecessor matches the current
    // batching: the file list has drifted and recovery must restart.
    let boundaries = vec![
        test_batch_record(1, "/x.rs", "/y.rs"),
        test_batch_record(0, "/w.rs", "/z.rs"),
    ];

    let error = indexer
        .validate_checkpoint(&checkpoint, &boundaries)
        .expect_err("Drifted batch boundaries must reject recovery");
    assert!(error.contains("boundary mismatch"));
}

#[test]
fn test_validate_checkpoint_passes_without_boundary_records() {
    let files = vec![
        test_file_entry("/a.rs"),
        test_file_entry("/b.rs"),
        test_file_entry("/c.rs"),
        test_file_entry("/d.rs"),
    ];
    let (indexer, _temp) = test_indexer_with_hash(&files, "current-hash");
    let checkpoint = test_checkpoint_record(1, "current-hash", files.len() as u32);

    // No persisted boundary records: the batch was never started, so
    // nothing stale exists and validation passes.
    indexer
        .validate_checkpoint(&checkpoint, &[])
        .expect("Missing boundary records must not block recovery");
}

#[test]
fn manifest_counts_come_from_the_persisted_manifest() {
    let files: Vec<FileEntry> = (0..5)
        .map(|index| test_file_entry(&format!("/f{index}.rs")))
        .collect();
    let (indexer, _temp) = test_indexer_with_hash(&files, "manifest-hash");

    assert_eq!(indexer.file_count().expect("file count"), 5);
    assert_eq!(indexer.total_batches().expect("batch count"), 3);
}

#[test]
fn batch_boundaries_and_hash_are_stable_across_scan_orders() {
    let mut forward: Vec<FileEntry> = ["/a.rs", "/b.rs", "/c.rs", "/d.rs", "/e.rs"]
        .iter()
        .map(|path| test_file_entry(path))
        .collect();
    forward.sort_by(|left, right| left.path.cmp(&right.path));
    let hash = FileIndexer::compute_file_list_hash(&forward);

    let (first, _first_temp) = test_indexer_with_hash(&forward, &hash);
    let mut reversed = forward.clone();
    reversed.reverse();
    let (second, _second_temp) = test_indexer_with_hash(&reversed, &hash);

    assert_eq!(first.file_list_hash(), second.file_list_hash());
    assert_eq!(
        first.total_batches().expect("batch count"),
        second.total_batches().expect("batch count")
    );
    for batch in 0..first.total_batches().expect("batch count") {
        let left = first.get_batch(batch).expect("batch");
        let right = second.get_batch(batch).expect("batch");
        assert_eq!(
            left.first().map(|entry| entry.path.clone()),
            right.first().map(|entry| entry.path.clone()),
            "batch {batch} must start at the same path"
        );
        assert_eq!(
            left.last().map(|entry| entry.path.clone()),
            right.last().map(|entry| entry.path.clone()),
            "batch {batch} must end at the same path"
        );
    }
}
