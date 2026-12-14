use super::*;
use crate::index::orchestrator::batch::result::{BatchAction, classify_batch_action};
use cce_scanner::FileEntry;

fn wave_entry(size: u64) -> FileEntry {
    FileEntry {
        path: std::path::PathBuf::from("a.rs"),
        relative_path: std::path::PathBuf::from("a.rs"),
        size,
        modified: chrono::Utc::now(),
        content_hash: None,
        language_info: None,
    }
}

#[test]
fn byte_waves_cut_on_accumulated_size() {
    let batch = [10, 20, 70, 5].map(wave_entry);
    assert_eq!(split_byte_waves(&batch, 100), vec![(0, 3), (3, 4)]);
}

#[test]
fn byte_waves_keep_oversized_file_whole() {
    let batch = [10, 500, 10].map(wave_entry);
    assert_eq!(split_byte_waves(&batch, 100), vec![(0, 1), (1, 2), (2, 3)]);
}

#[test]
fn byte_waves_disabled_by_zero_budget() {
    let batch = [10, 20, 70].map(wave_entry);
    assert_eq!(split_byte_waves(&batch, 0), vec![(0, 3)]);
    let empty: Vec<FileEntry> = Vec::new();
    assert!(split_byte_waves(&empty, 100).is_empty());
}

#[test]
fn batch_level_error_stops_loop_even_with_file_failures() {
    // A storage fault (new error) must break the whole run, not just skip
    // the batch, regardless of how many individual files failed.
    assert_eq!(classify_batch_action(1, 0), BatchAction::Stop);
    assert_eq!(classify_batch_action(2, 5), BatchAction::Stop);
}

#[test]
fn file_failures_continue_without_stopping() {
    // Bad files must not halt remaining batches: continue, don't stop.
    assert_eq!(classify_batch_action(0, 1), BatchAction::Continue);
    assert_eq!(classify_batch_action(0, 3), BatchAction::Continue);
}

#[test]
fn clean_batch_proceeds() {
    assert_eq!(classify_batch_action(0, 0), BatchAction::Proceed);
}
