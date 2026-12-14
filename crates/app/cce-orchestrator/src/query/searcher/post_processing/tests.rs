use super::{dedup_by_alignment_key, demote_references_for_sort};
use crate::query::types::SearchResult;

fn hit(id: &str, entity: u64, score: f32) -> SearchResult {
    SearchResult {
        id: id.to_string(),
        entity_ids: vec![cce_types::EntityId(entity)],
        score,
        original_score: score,
        ..Default::default()
    }
}

#[test]
fn dedup_keeps_highest_score_per_alignment_key() {
    let results = vec![
        hit("group_1_bm25_0", 7, 1.0),
        hit("group_1_bm25_1", 7, 2.0),
        hit("group_2_bm25_0", 9, 0.5),
    ];
    let deduped = dedup_by_alignment_key(results);
    assert_eq!(deduped.len(), 2);
    let kept: Vec<f32> = {
        let mut scores: Vec<f32> = deduped.iter().map(|r| r.score).collect();
        scores.sort_by(|a, b| b.partial_cmp(a).unwrap());
        scores
    };
    assert_eq!(kept, vec![2.0, 0.5]);
}

#[test]
fn dedup_keeps_unkeyed_results() {
    let unkeyed = SearchResult {
        id: String::new(),
        ..Default::default()
    };
    let results = vec![unkeyed, hit("group_1_bm25_0", 7, 1.0)];
    let deduped = dedup_by_alignment_key(results);
    assert_eq!(deduped.len(), 2);
}

fn reference_hit(id: &str, score: f32) -> SearchResult {
    SearchResult {
        id: id.to_string(),
        score,
        original_score: score,
        content_state: crate::query::types::ContentState::Reference(
            crate::query::types::DowngradeReason::OverLimit,
        ),
        ..Default::default()
    }
}

#[test]
fn demote_prefers_full_body_within_tolerance() {
    let full = hit("full", 1, 0.80);
    let reference = reference_hit("reference", 0.805);
    let sorted = demote_references_for_sort(vec![reference, full]);
    assert_eq!(sorted[0].id, "full");
}

#[test]
fn demote_keeps_score_order_beyond_tolerance() {
    let full = hit("full", 1, 0.70);
    let reference = reference_hit("reference", 0.90);
    let sorted = demote_references_for_sort(vec![full, reference]);
    assert_eq!(sorted[0].id, "reference");
}
