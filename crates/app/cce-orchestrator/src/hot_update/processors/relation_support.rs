//! Support helpers extracted from `RelationUpdateProcessor`.
//!
//! These pure functions are intentionally free of async/IO so they can be
//! unit-tested independently. The processor remains the orchestration facade;
//! this module holds the algorithmic core for fingerprint scoping and
//! candidate-dependents collection.

use std::collections::{HashMap, HashSet, VecDeque};

use cce_codegraph::index::RelationIndexView;
use cce_types::normalize_project_path;

/// Whether the symbol-fingerprint scope is too large relative to the project.
pub fn scope_exceeds_ratio(scope_len: usize, project_files: usize, ratio: f64) -> bool {
    ratio > 0.0 && project_files > 0 && scope_len as f64 > project_files as f64 * ratio
}

/// Files whose symbols the candidate resolution could consult, bounded
/// by the dependency graph: the replaced set plus its transitive
/// dependents and dependencies in both the old and the new graph.
pub fn symbol_fingerprint_scope<O: RelationIndexView, N: RelationIndexView>(
    old_index: &O,
    new_index: &N,
    replaced_files: &HashSet<String>,
    max_depth: usize,
) -> HashSet<String> {
    let unlimited = max_depth == 0;
    let mut scope = HashSet::new();
    for file in replaced_files {
        // Union BFS for dependents
        {
            let mut visited: HashSet<String> = HashSet::new();
            let mut queue: VecDeque<(String, usize)> = VecDeque::new();
            visited.insert(file.clone());
            queue.push_back((file.clone(), 0));
            while let Some((cur, depth)) = queue.pop_front() {
                if !unlimited && depth >= max_depth {
                    continue;
                }
                let mut neighbors: HashSet<String> = HashSet::new();
                for nb in old_index.dependents_of(&cur) {
                    neighbors.insert(normalize_project_path(&nb));
                }
                for nb in new_index.dependents_of(&cur) {
                    neighbors.insert(normalize_project_path(&nb));
                }
                for nb in neighbors {
                    if visited.insert(nb.clone()) {
                        if !replaced_files.contains(&nb) {
                            scope.insert(nb.clone());
                        }
                        queue.push_back((nb, depth + 1));
                    }
                }
            }
        }
        // Union BFS for dependencies
        {
            let mut visited: HashSet<String> = HashSet::new();
            let mut queue: VecDeque<(String, usize)> = VecDeque::new();
            visited.insert(file.clone());
            queue.push_back((file.clone(), 0));
            while let Some((cur, depth)) = queue.pop_front() {
                if !unlimited && depth >= max_depth {
                    continue;
                }
                let mut neighbors: HashSet<String> = HashSet::new();
                for nb in old_index.dependencies_of(&cur) {
                    neighbors.insert(normalize_project_path(&nb));
                }
                for nb in new_index.dependencies_of(&cur) {
                    neighbors.insert(normalize_project_path(&nb));
                }
                for nb in neighbors {
                    if visited.insert(nb.clone()) {
                        if !replaced_files.contains(&nb) {
                            scope.insert(nb.clone());
                        }
                        queue.push_back((nb, depth + 1));
                    }
                }
            }
        }
    }
    scope
}

/// Collect the files that must be rebuilt alongside the changed set:
/// transitive dependents over import edges (cost 1) and caller-derived edges (cost 2).
///
/// Iterative-deepening semantics: the frontier is expanded until it is empty
/// and the collected set is always the full transitive closure. `max_depth`
/// bounds the rounds as a safety cap only — when a discovery beyond the cap
/// occurs the returned `truncated` flag tells the caller to fall back to a
/// full rebuild instead of publishing a graph with stale deep-layer edges.
pub fn collect_candidate_dependents<V: RelationIndexView>(
    index: &V,
    changed_files: &HashSet<String>,
    max_depth: usize,
) -> (HashSet<String>, bool) {
    let unlimited = max_depth == 0;
    let mut best: HashMap<String, usize> = HashMap::new();
    let mut dependents: HashSet<String> = HashSet::new();
    let mut queue: Vec<(String, usize)> = Vec::new();
    for path in changed_files {
        best.insert(path.clone(), 0);
        queue.push((path.clone(), 0));
    }
    let mut truncated = false;

    while let Some((path, cost)) = queue.pop() {
        // Strong edges: import dependents.
        let import_cost = cost + 1;
        for dependent in index.dependents_of(&path) {
            let dependent = normalize_project_path(&dependent);
            if import_cost < best.get(&dependent).copied().unwrap_or(usize::MAX) {
                if !unlimited && import_cost > max_depth {
                    truncated = true;
                }
                best.insert(dependent.clone(), import_cost);
                dependents.insert(dependent.clone());
                queue.push((dependent, import_cost));
            }
        }
        // Weak edges: files whose entities call an entity of `path`.
        let call_cost = cost + 2;
        for entity in index.entities_of_file(&path) {
            for caller in index.callers_of(entity.id) {
                let Some(caller_file) = index.entity_file_of(caller) else {
                    continue;
                };
                let caller_file = normalize_project_path(&caller_file);
                if call_cost < best.get(&caller_file).copied().unwrap_or(usize::MAX) {
                    if !unlimited && call_cost > max_depth {
                        truncated = true;
                    }
                    best.insert(caller_file.clone(), call_cost);
                    dependents.insert(caller_file.clone());
                    queue.push((caller_file, call_cost));
                }
            }
            for caller_file in index.file_callers_of(entity.id) {
                let caller_file = normalize_project_path(&caller_file);
                if call_cost < best.get(&caller_file).copied().unwrap_or(usize::MAX) {
                    if !unlimited && call_cost > max_depth {
                        truncated = true;
                    }
                    best.insert(caller_file.clone(), call_cost);
                    dependents.insert(caller_file.clone());
                    queue.push((caller_file, call_cost));
                }
            }
        }
    }
    (dependents, truncated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cce_codegraph::index::EntityIndexOps;
    use cce_types::{Entity, EntityId, RelationType, ResolvedRelation};

    fn chain_entity(id: u64, name: &str) -> Entity {
        Entity {
            id: EntityId(id),
            kind: cce_types::EntityKind::Function,
            name: name.to_string(),
            signature: String::new(),
            parameters: Vec::new(),
            return_type: None,
            span: cce_types::Span::new(0, 0, 0, 0, 0, 0),
            depth: 0,
            parent: None,
            children: Vec::new(),
            doc_comment: None,
            modifiers: Vec::new(),
            attributes: std::collections::HashMap::new(),
            metadata: std::collections::HashMap::new(),
            is_stdlib: false,
            subtype: None,
            stdlib_category: None,
        }
    }

    fn call_relation(caller: u64, callee: u64) -> ResolvedRelation {
        ResolvedRelation {
            caller: EntityId(caller),
            callee_id: Some(EntityId(callee)),
            callee_name: format!("fn_{callee}"),
            relation_type: RelationType::DirectCall,
            span: cce_types::Span::new(0, 0, 0, 0, 0, 0),
            is_external: false,
            external_type: None,
            callee_symbol: None,
            stdlib_category: None,
            owner_type: None,
            call_context: cce_types::relation::CallContext::Direct,
            overload_signature: None,
            call_frequency: 1,
            cfg_condition: None,
        }
    }

    /// Five-hop call chain a.rs <- b.rs <- c.rs <- d.rs <- e.rs: each file
    /// owns one function and its function is called by the next file's
    /// function, so changing a.rs propagates through four caller hops.
    fn five_hop_index() -> cce_codegraph::RelationIndex {
        let index = cce_codegraph::RelationIndex::new();
        let files = ["a.rs", "b.rs", "c.rs", "d.rs", "e.rs"];
        for (offset, path) in files.iter().enumerate() {
            index.add_function_with_path(
                EntityId(offset as u64 + 1),
                chain_entity(offset as u64 + 1, &format!("fn_{}", offset + 1)),
                path.to_string(),
            );
        }
        for callee in 1..=4u64 {
            index.add_resolved_relation(call_relation(callee + 1, callee));
        }
        index
    }

    #[test]
    fn five_hop_chain_beyond_default_depth_signals_truncation() {
        let index = five_hop_index();
        let changed: HashSet<String> = HashSet::from(["a.rs".to_string()]);
        let (dependents, truncated) = collect_candidate_dependents(&index, &changed, 3);
        // The closure is complete regardless of the cap; the truncation flag
        // is what makes the caller fall back to a full rebuild.
        for path in ["b.rs", "c.rs", "d.rs", "e.rs"] {
            assert!(
                dependents.contains(path),
                "transitive closure must contain {path}"
            );
        }
        assert!(
            truncated,
            "a five-hop chain under depth 3 must flag frontier truncation"
        );
    }

    #[test]
    fn five_hop_chain_within_depth_is_not_truncated() {
        let index = five_hop_index();
        let changed: HashSet<String> = HashSet::from(["a.rs".to_string()]);
        let (dependents, truncated) = collect_candidate_dependents(&index, &changed, 8);
        assert_eq!(dependents.len(), 4);
        assert!(
            !truncated,
            "a cap covering the whole chain must not flag truncation"
        );
    }

    #[test]
    fn unlimited_depth_never_truncates() {
        let index = five_hop_index();
        let changed: HashSet<String> = HashSet::from(["a.rs".to_string()]);
        let (dependents, truncated) = collect_candidate_dependents(&index, &changed, 0);
        assert_eq!(dependents.len(), 4);
        assert!(!truncated);
    }

    #[test]
    fn changed_set_itself_is_excluded_from_dependents() {
        let index = five_hop_index();
        let changed: HashSet<String> = HashSet::from(["a.rs".to_string()]);
        let (dependents, _) = collect_candidate_dependents(&index, &changed, 0);
        assert!(!dependents.contains("a.rs"));
    }
}
