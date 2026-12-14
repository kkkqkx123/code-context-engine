use super::*;
use crate::index::vector_store::{MetadataStore, in_memory_metadata_store};
use cce_storage_common::MetadataStorage;

async fn seed_hashes(store: &MetadataStore, root: &str, epoch: i64, hashes: &[(&str, &str)]) {
    store
        .ensure_project(1, root)
        .await
        .expect("project should be ensured");
    let entries: Vec<(String, String)> = hashes
        .iter()
        .map(|(path, hash)| (path.to_string(), hash.to_string()))
        .collect();
    store
        .files_record_hashes(1, epoch, &entries)
        .await
        .expect("hashes should seed");
}

#[test]
fn test_change_detector_creation() {
    let db = in_memory_metadata_store().unwrap();
    let _detector = ChangeDetector::new(db, ScanOptions::default());
}

#[tokio::test]
async fn test_check_changes_detects_pure_deletion() {
    // Create a temp directory that acts as the "project root" with no files.
    let tmp = std::env::temp_dir().join(format!("cce_test_deletion_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    let db = in_memory_metadata_store().unwrap();
    let mut detector = ChangeDetector::new(
        db.clone(),
        ScanOptions {
            root_path: tmp.to_string_lossy().to_string(),
            ..Default::default()
        },
    );
    detector.set_project_id(1);

    // Insert a file record directly into the store so the detector believes
    // a file exists that is no longer on disk.
    seed_hashes(&db, &tmp.to_string_lossy(), 0, &[("deleted.rs", "hash1")]).await;

    // check_changes should detect the deletion (DB has 1 file, disk has 0).
    assert!(detector.check_changes().await, "must detect pure deletion");

    // Cleanup
    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn test_delete_by_path_removes_hash_record() {
    let db = in_memory_metadata_store().unwrap();
    seed_hashes(&db, "/tmp", 0, &[("deleted.rs", "hash1")]).await;

    // Verify the record exists.
    let before = db.files_visible_hashes(1).await.unwrap();
    assert!(
        before
            .iter()
            .any(|entry| entry.path == "deleted.rs"
                && entry.content_hash.as_deref() == Some("hash1")),
        "hash must exist before deletion"
    );

    // Delete through the contract.
    db.files_remove_hashes(1, 0, &["deleted.rs".to_string()])
        .await
        .unwrap();

    // Verify the record is gone.
    let after = db.files_visible_hashes(1).await.unwrap();
    assert!(
        after.iter().all(|entry| entry.path != "deleted.rs"),
        "hash must be removed after deletion"
    );
}

#[tokio::test]
async fn test_check_changes_returns_false_when_no_changes() {
    let tmp = std::env::temp_dir().join(format!("cce_test_nochange_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    // Create a file that the scanner will find.
    std::fs::write(tmp.join("main.rs"), "fn main() {}").unwrap();

    let db = in_memory_metadata_store().unwrap();
    let mut detector = ChangeDetector::new(
        db.clone(),
        ScanOptions {
            root_path: tmp.to_string_lossy().to_string(),
            ..Default::default()
        },
    );
    detector.set_project_id(1);

    // Initialize the detector so it stores the hash for main.rs.
    detector.initialize().await.unwrap();

    // No changes: same file, same content → false.
    assert!(!detector.check_changes().await, "no changes expected");

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn test_delete_file_then_scan_twice_returns_no_change_on_second_scan() {
    let tmp = std::env::temp_dir().join(format!("cce_test_deltwice_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let file_path = tmp.join("main.rs");
    std::fs::write(&file_path, "fn main() {}").unwrap();

    let db = in_memory_metadata_store().unwrap();
    let mut detector = ChangeDetector::new(
        db.clone(),
        ScanOptions {
            root_path: tmp.to_string_lossy().to_string(),
            ..Default::default()
        },
    );
    detector.set_project_id(1);

    // Initialize → stores hash in DB.
    detector.initialize().await.unwrap();

    // Delete the file from disk.
    std::fs::remove_file(&file_path).unwrap();

    // First scan: must detect the deletion.
    assert!(
        detector.check_changes().await,
        "first scan must detect deletion"
    );

    // Simulate commit_file_hashes: remove the hash record from the store.
    // The detector keys on the project-relative path.
    db.files_remove_hashes(1, 0, &["main.rs".to_string()])
        .await
        .unwrap();

    // Second scan: no changes expected (file is gone and hash is removed).
    assert!(
        !detector.check_changes().await,
        "second scan must return no changes after hash is removed"
    );

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn test_check_changes_detects_deletion_with_balanced_counts() {
    // A deletion plus an addition in the same batch balances the counts:
    // the naive "DB count > disk count" check misses the removal. The
    // addition here is unhashable (oversized file), so the per-file hash
    // loop cannot catch it either — only the exact set difference does.
    let tmp = std::env::temp_dir().join(format!("cce_test_balanced_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::write(tmp.join("kept.rs"), "ab").unwrap();
    // Larger than max_file_size -> scanner reports no content hash.
    std::fs::write(tmp.join("big.bin"), "01234567").unwrap();

    let opts = ScanOptions {
        root_path: tmp.to_string_lossy().to_string(),
        max_file_size: Some(4),
        ..Default::default()
    };

    let db = in_memory_metadata_store().unwrap();
    let mut detector = ChangeDetector::new(db.clone(), opts.clone());
    detector.set_project_id(1);

    // Hash of kept.rs as the scanner computes it (big.bin stays unhashable).
    let mut scanner = FSScanner::new();
    let scanned = scanner.scan(&opts).unwrap();
    let kept_hash = scanned
        .iter()
        .find(|e| e.path.ends_with("kept.rs"))
        .expect("kept.rs must be scanned")
        .content_hash
        .clone()
        .expect("kept.rs must be hashed");
    assert!(
        scanned
            .iter()
            .find(|e| e.path.ends_with("big.bin"))
            .expect("big.bin must be scanned")
            .content_hash
            .is_none(),
        "big.bin must be unhashable under max_file_size = 4"
    );

    // DB holds kept.rs (matching) and deleted.rs (no longer on disk).
    seed_hashes(
        &db,
        &tmp.to_string_lossy(),
        0,
        &[("kept.rs", &kept_hash), ("deleted.rs", "h1")],
    )
    .await;

    // disk_count (2) == db_count (2), so a count-only deletion check
    // would return false and miss the removal of deleted.rs.
    assert!(
        detector.check_changes().await,
        "balanced add+delete batch must still detect the deletion"
    );

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn test_scan_and_detect_detects_modification_across_incremental_scans() {
    // A file modified between two scans must be classified as "modified"
    // even though the second scan reuses the first scan's hashes (its
    // size changes, so the reuse fingerprint misses and the file is
    // re-hashed with the fresh content).
    let tmp = std::env::temp_dir().join(format!("cce_test_incr_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::write(tmp.join("main.rs"), "fn main() {}").unwrap();

    let opts = ScanOptions {
        root_path: tmp.to_string_lossy().to_string(),
        ..Default::default()
    };

    let db = in_memory_metadata_store().unwrap();
    let mut detector = ChangeDetector::new(db.clone(), opts.clone());
    detector.set_project_id(1);
    detector.initialize().await.unwrap();

    // First detection round: nothing changed.
    let first = detector.scan_and_detect().await.unwrap();
    assert!(first.added.is_empty() && first.modified.is_empty());
    assert_eq!(first.unchanged, vec![PathBuf::from("main.rs")]);

    // Modify the file (size changes -> fingerprint differs -> re-hash).
    std::fs::write(tmp.join("main.rs"), "fn main() {}\nfn extra() {}").unwrap();

    let second = detector.scan_and_detect().await.unwrap();
    assert!(second.added.is_empty());
    assert_eq!(second.modified, vec![PathBuf::from("main.rs")]);
    assert!(second.unchanged.is_empty());

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn test_incremental_reuse_preserves_unchanged_classification() {
    // Repeated scans of an untouched tree stay "unchanged": the reuse
    // path (same size + mtime) must produce the same classification as
    // the full scan it replaces.
    let tmp = std::env::temp_dir().join(format!("cce_test_reuse_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::write(tmp.join("a.rs"), "fn a() {}").unwrap();
    std::fs::write(tmp.join("b.rs"), "fn b() {}").unwrap();

    let opts = ScanOptions {
        root_path: tmp.to_string_lossy().to_string(),
        ..Default::default()
    };

    let db = in_memory_metadata_store().unwrap();
    let mut detector = ChangeDetector::new(db.clone(), opts.clone());
    detector.set_project_id(1);
    detector.initialize().await.unwrap();

    for _ in 0..3 {
        let result = detector.scan_and_detect().await.unwrap();
        assert!(result.added.is_empty(), "no additions: {:?}", result.added);
        assert!(
            result.modified.is_empty(),
            "no modifications: {:?}",
            result.modified
        );
        assert_eq!(result.unchanged.len(), 2);
        assert!(result.removed.is_empty());
    }

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn test_scan_and_detect_batch_read_matches_pointwise_results() {
    // The batch hash load must produce the same added/modified/unchanged
    // classification as the old per-file lookups, including epoch
    // isolation: records in a non-active epoch must be invisible.
    let tmp = std::env::temp_dir().join(format!("cce_test_batch_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::write(tmp.join("new.rs"), "fn new() {}").unwrap();
    std::fs::write(tmp.join("mod.rs"), "fn kept() {}").unwrap();
    std::fs::write(tmp.join("changed.rs"), "fn old() {}").unwrap();

    let opts = ScanOptions {
        root_path: tmp.to_string_lossy().to_string(),
        ..Default::default()
    };

    let db = in_memory_metadata_store().unwrap();
    let mut detector = ChangeDetector::new(db.clone(), opts.clone());
    detector.set_project_id(1);

    let mut scanner = FSScanner::new();
    let scanned = scanner.scan(&opts).unwrap();
    let hash_of = |name: &str| {
        scanned
            .iter()
            .find(|e| e.path.ends_with(name))
            .unwrap_or_else(|| panic!("{name} must be scanned"))
            .content_hash
            .clone()
            .expect("file must be hashed")
    };
    let mod_hash = hash_of("mod.rs");

    seed_hashes(
        &db,
        &tmp.to_string_lossy(),
        0,
        &[
            // Unchanged: hash matches the disk content.
            ("mod.rs", &mod_hash),
            // Modified: stored hash differs from the disk content.
            ("changed.rs", "stale-hash"),
        ],
    )
    .await;
    // new.rs exists only in a non-active epoch (1): the active epoch
    // (0) snapshot must not see it, so it stays "added".
    seed_hashes(
        &db,
        &tmp.to_string_lossy(),
        1,
        &[("new.rs", &hash_of("new.rs"))],
    )
    .await;

    let result = detector.scan_and_detect().await.unwrap();
    assert!(
        result.removed.is_empty(),
        "no files removed: {:?}",
        result.removed
    );
    assert_eq!(
        result.added,
        vec![PathBuf::from("new.rs")],
        "new.rs must be added (epoch-1 record is isolated)"
    );
    assert_eq!(result.modified, vec![PathBuf::from("changed.rs")]);
    assert_eq!(result.unchanged, vec![PathBuf::from("mod.rs")]);

    let _ = std::fs::remove_dir_all(&tmp);
}

/// Seed an inherited publication: generation 1 is full, generation 2
/// inherits from it and owns only `src/changed.rs`, with `src/gone.rs`
/// registered as deleted.
async fn seed_inherited_view(db: &MetadataStore) {
    use cce_storage_common::metadb::OverrideDisposition;

    db.ensure_project(1, "/tmp").await.unwrap();
    db.manifest_begin_building(1, 1, "gen-1", None)
        .await
        .unwrap();
    db.manifest_activate(1, 1, 0, "gen-1", None).await.unwrap();
    let epoch1: Vec<(String, String)> = [
        "src/keep.rs",
        "src/gone.rs",
        "src/removed.rs",
        "src/changed.rs",
    ]
    .into_iter()
    .map(|path| (path.to_string(), format!("hash-{path}")))
    .collect();
    db.files_record_hashes(1, 1, &epoch1).await.unwrap();
    db.manifest_begin_building(1, 2, "gen-2", None)
        .await
        .unwrap();
    db.manifest_set_parent(1, "gen-2", Some(1)).await.unwrap();
    db.manifest_activate(1, 2, 0, "gen-2", None).await.unwrap();
    db.files_record_hashes(
        1,
        2,
        &[("src/changed.rs".to_string(), "hash-changed".to_string())],
    )
    .await
    .unwrap();
    db.overrides_upsert_batch(
        1,
        2,
        &[("src/gone.rs".to_string(), OverrideDisposition::Deleted)],
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn stored_hashes_merge_parent_chain_and_honor_overrides() {
    use std::path::Path;

    let db = in_memory_metadata_store().unwrap();
    seed_inherited_view(&db).await;
    let mut detector = ChangeDetector::new(db.clone(), ScanOptions::default());
    detector.set_project_id(1);

    let stored = detector.load_stored_hashes().await.unwrap();
    assert_eq!(
        stored.get(Path::new("src/keep.rs")).map(String::as_str),
        Some("hash-src/keep.rs"),
        "unchanged files must resolve against the inherited parent"
    );
    assert_eq!(
        stored.get(Path::new("src/changed.rs")).map(String::as_str),
        Some("hash-changed"),
        "own-generation rows win"
    );
    assert!(
        !stored.contains_key(Path::new("src/gone.rs")),
        "deleted files' parent rows must stay hidden"
    );
}

#[tokio::test]
async fn stored_hash_resolves_own_generation_before_ancestors() {
    use std::path::Path;

    let db = in_memory_metadata_store().unwrap();
    seed_inherited_view(&db).await;
    let mut detector = ChangeDetector::new(db.clone(), ScanOptions::default());
    detector.set_project_id(1);
    let stored = detector.load_stored_hashes().await.unwrap();

    // src/changed.rs owns rows in both generations with different
    // hashes: the own-generation row must win, or a reverted file would
    // read as unchanged while scan_and_detect classifies it as modified.
    assert_eq!(
        stored.get(Path::new("src/changed.rs")).map(String::as_str),
        Some("hash-changed"),
        "own-generation rows win over inherited rows"
    );
    assert_eq!(
        stored.get(Path::new("src/keep.rs")).map(String::as_str),
        Some("hash-src/keep.rs"),
        "unchanged files resolve against the inherited parent"
    );
    assert!(
        !stored.contains_key(Path::new("src/gone.rs")),
        "overridden files must not resolve against an ancestor"
    );
}

#[tokio::test]
async fn removed_detection_covers_parent_resident_files() {
    let db = in_memory_metadata_store().unwrap();
    seed_inherited_view(&db).await;
    let mut detector = ChangeDetector::new(db.clone(), ScanOptions::default());
    detector.set_project_id(1);

    // Disk only still has the changed file: both parent-resident files
    // are reported removed; the overridden `src/gone.rs` must never be
    // reported because its visibility is already settled by the override.
    let current: HashSet<PathBuf> = [PathBuf::from("src/changed.rs")].into_iter().collect();
    let mut removed = detector.find_removed_files(&current).await.unwrap();
    removed.sort();
    assert_eq!(
        removed,
        vec![
            PathBuf::from("src/keep.rs"),
            PathBuf::from("src/removed.rs")
        ]
    );
}
