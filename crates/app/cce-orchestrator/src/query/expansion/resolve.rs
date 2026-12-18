//! Expansion unit resolution.

use super::resolver::*;
use super::scoring::*;
use super::units::*;
use std::collections::{HashMap, HashSet};
use std::path::Path;

use cce_storage_common::source::SourceFileCache;

use super::super::annotation::{ExpandedUnit, ExpansionOrigin};
use super::super::expansion_scoring::seed_weight;
use super::super::relation_searcher::{RelationQueryOptions, RelationSearcher};
use cce_codegraph::index::snapshot_query::SnapshotEntityQueryOps;

/// Scored forward-expansion candidate: score, edge, neighbour name, discovery order.
pub(crate) type ForwardCandidate = (f32, cce_types::ResolvedRelation, String, usize);
/// Scored backward-expansion candidate: score, edge, neighbour name, neighbour file, discovery order.
pub(crate) type BackwardCandidate = (f32, cce_types::ResolvedRelation, String, String, usize);

pub fn resolve_expansion_units_with_filter(
    searcher: &RelationSearcher,
    project_root: &Path,
    request: ExpansionRequest,
) -> (Vec<ExpandedUnit>, Vec<ExpandedUnit>) {
    let ExpansionRequest {
        file_path,
        start_line,
        end_line,
        forward_budget,
        backward_budget,
        include_callers,
        domains,
        path_filter,
        primary_score,
        query_terms,
        scoring,
        shaping,
    } = request;
    if forward_budget == 0 && (!include_callers || backward_budget == 0) {
        return (Vec::new(), Vec::new());
    }
    let snapshot = searcher.query().index();
    let domains = if domains.is_empty() {
        vec!["call".to_string()]
    } else {
        domains.to_vec()
    };
    let fetch = forward_budget
        .max(if include_callers { backward_budget } else { 0 })
        .max(1);
    let options = RelationQueryOptions {
        relation_domains: domains,
        include_external: false,
        limit: (fetch.saturating_mul(4)).clamp(16, 64),
        ..RelationQueryOptions::default()
    };

    let first_row = start_line.min(end_line).saturating_sub(1) as usize;
    let last_row = start_line.max(end_line).saturating_sub(1) as usize;
    let (first_row, last_row) = (first_row.min(last_row), first_row.max(last_row));
    let mut seeds = snapshot.get_entities_in_line_range(file_path.as_str(), first_row, last_row);
    seeds.sort_by(|a, b| {
        overlap_len(*a, first_row, last_row, snapshot)
            .cmp(&overlap_len(*b, first_row, last_row, snapshot))
            .reverse()
            .then_with(|| span_len(*a, snapshot).cmp(&span_len(*b, snapshot)))
            .then_with(|| a.0.cmp(&b.0))
    });
    seeds.truncate(shaping.max_seeds.max(1));
    if seeds.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let seed_set: HashSet<cce_types::EntityId> = seeds.iter().copied().collect();

    let mut cache = SourceFileCache::new();
    let mut forward_scored: HashMap<cce_types::EntityId, ForwardCandidate> = HashMap::new();
    let mut forward_discovery: usize = 0;
    for (seed_rank, entity_id) in seeds.iter().enumerate() {
        let seed = seed_weight(
            primary_score,
            seed_overlap_ratio(*entity_id, first_row, last_row, snapshot),
            seed_rank,
        );
        for relation in searcher.get_callees_paginated(*entity_id, &options) {
            let Some(callee) = relation.callee_id else {
                continue;
            };
            if seed_set.contains(&callee) {
                continue;
            }
            if let Some(neighbour_file) = searcher.query().index().get_file_path_by_entity(callee)
                && !path_filter.allows(&neighbour_file)
            {
                continue;
            }
            let score = scored_neighbour(searcher, &relation, callee, seed, &query_terms, scoring);
            let name = neighbour_name(searcher, callee, Some(relation.callee_name.as_str()));
            forward_discovery += 1;
            let discovery = forward_discovery;
            match forward_scored.get(&callee) {
                Some((existing_score, _, _, _)) if *existing_score >= score => {}
                _ => {
                    forward_scored.insert(callee, (score, relation, name, discovery));
                }
            }
        }
    }
    let mut forward_ranked: Vec<(cce_types::EntityId, ForwardCandidate)> =
        forward_scored.into_iter().collect();
    forward_ranked.sort_by(|a, b| b.1.0.total_cmp(&a.1.0).then_with(|| a.1.3.cmp(&b.1.3)));
    let mut forward = Vec::new();
    for (callee, (score, relation, name, _)) in &forward_ranked {
        if forward.len() >= forward_budget {
            break;
        }
        if let Some(unit) = snippet_unit(
            searcher,
            project_root,
            &mut cache,
            SnippetParts {
                entity_id: *callee,
                name: name.clone(),
                caller_file: file_path.as_str(),
                origin: ExpansionOrigin::Forward,
                edge_label: "calls",
            },
            ScoredEdge {
                relation,
                score: *score,
            },
            shaping.clone(),
        ) {
            forward.push(unit);
        }
    }

    let mut backward = Vec::new();
    if include_callers && backward_budget > 0 {
        let mut backward_scored: HashMap<cce_types::EntityId, BackwardCandidate> = HashMap::new();
        let mut backward_discovery: usize = 0;
        for (seed_rank, entity_id) in seeds.iter().enumerate() {
            let seed = seed_weight(
                primary_score,
                seed_overlap_ratio(*entity_id, first_row, last_row, snapshot),
                seed_rank,
            );
            for relation in searcher.get_callers_paginated(*entity_id, &options) {
                let caller = relation.caller;
                if seed_set.contains(&caller) {
                    continue;
                }
                let Some(neighbour_file) = searcher.query().index().get_file_path_by_entity(caller)
                else {
                    continue;
                };
                if !path_filter.allows(&neighbour_file) {
                    continue;
                }
                let score =
                    scored_neighbour(searcher, &relation, caller, seed, &query_terms, scoring);
                let name = neighbour_name(searcher, caller, None);
                backward_discovery += 1;
                let discovery = backward_discovery;
                match backward_scored.get(&caller) {
                    Some((existing_score, _, _, _, _)) if *existing_score >= score => {}
                    _ => {
                        backward_scored
                            .insert(caller, (score, relation, name, neighbour_file, discovery));
                    }
                }
            }
        }
        let mut backward_ranked: Vec<(cce_types::EntityId, BackwardCandidate)> =
            backward_scored.into_iter().collect();
        backward_ranked.sort_by(|a, b| b.1.0.total_cmp(&a.1.0).then_with(|| a.1.4.cmp(&b.1.4)));
        for (caller, (score, relation, name, neighbour_file, _)) in &backward_ranked {
            if backward.len() >= backward_budget {
                break;
            }
            let edge_label = if relation.relation_type.is_constructor_call() {
                "constructed by"
            } else {
                "called by"
            };
            // The callsite lives in the caller file, so the neighbour
            // file already resolved for the path filter doubles as the
            // window file; no second snapshot lookup is needed.
            if let Some(unit) = snippet_unit(
                searcher,
                project_root,
                &mut cache,
                SnippetParts {
                    entity_id: *caller,
                    name: name.clone(),
                    caller_file: neighbour_file.as_str(),
                    origin: ExpansionOrigin::Backward,
                    edge_label,
                },
                ScoredEdge {
                    relation,
                    score: *score,
                },
                shaping.clone(),
            ) {
                backward.push(unit);
            }
        }
    }
    (forward, backward)
}
