//! Epoch alignment and change classification.

use std::collections::HashMap;

use cce_api::models::{WikiFileChange, WikiFileHash};

pub fn epochs_aligned(relation_epoch: i64, manifest_relation_epoch: i64) -> bool {
    relation_epoch == manifest_relation_epoch
}

/// Classify baseline hashes against the current visible hashes.
pub fn classify_changes(
    baseline: &[WikiFileHash],
    current: &[WikiFileHash],
) -> Vec<WikiFileChange> {
    let baseline_map: HashMap<&str, Option<&str>> = baseline
        .iter()
        .map(|entry| (entry.path.as_str(), entry.content_hash.as_deref()))
        .collect();
    let current_map: HashMap<&str, Option<&str>> = current
        .iter()
        .map(|entry| (entry.path.as_str(), entry.content_hash.as_deref()))
        .collect();
    let mut changes: Vec<WikiFileChange> = Vec::new();
    for (path, hash) in &current_map {
        match baseline_map.get(*path) {
            None => changes.push(WikiFileChange {
                path: (*path).to_string(),
                change: "added".to_string(),
            }),
            Some(previous) => {
                if previous != hash {
                    changes.push(WikiFileChange {
                        path: (*path).to_string(),
                        change: "changed".to_string(),
                    });
                }
            }
        }
    }
    for path in baseline_map.keys() {
        if !current_map.contains_key(*path) {
            changes.push(WikiFileChange {
                path: (*path).to_string(),
                change: "removed".to_string(),
            });
        }
    }
    changes.sort_by(|left, right| left.path.cmp(&right.path));
    changes
}
