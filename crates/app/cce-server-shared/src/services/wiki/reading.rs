//! Reading path computation.

use std::collections::BTreeSet;

use cce_api::models::WikiReadingEntry;

pub fn compute_reading_path(
    files: &[(String, f64)],
    entry_candidates: &BTreeSet<String>,
) -> Vec<WikiReadingEntry> {
    let mut entries: Vec<WikiReadingEntry> = Vec::with_capacity(files.len());
    let mut sorted = files.to_vec();
    sorted.sort_by(|left, right| {
        right
            .1
            .partial_cmp(&left.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.0.cmp(&right.0))
    });
    for (path, pagerank) in &sorted {
        let reason = if entry_candidates.contains(path) {
            "entry_candidate"
        } else {
            "pagerank_order"
        };
        entries.push(WikiReadingEntry {
            path: path.clone(),
            reason: reason.to_string(),
            pagerank: *pagerank,
        });
    }
    entries.sort_by(|left, right| {
        let left_entry = left.reason == "entry_candidate";
        let right_entry = right.reason == "entry_candidate";
        right_entry
            .cmp(&left_entry)
            .then_with(|| {
                right
                    .pagerank
                    .partial_cmp(&left.pagerank)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| left.path.cmp(&right.path))
    });
    entries
}
