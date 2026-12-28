use std::collections::{HashMap, HashSet};

use cce_types::{EntityId, ResolvedRelation};
use dashmap::DashMap;

use crate::index::compact::CompactRelationIndex;
use crate::index::core::{RelationEdgeSet, RelationIndex};

/// Precomputed read-only indexes for high-concurrency queries.
///
/// Built once during snapshot creation (`O(entries)`) and then shared via
/// `Arc` for lock-free `O(1)` lookups. Avoids per-query `DashMap` read locks
/// and full-index scans for callee->callers reverse lookups.
#[derive(Debug, Clone, Default)]
pub struct QueryOptimizedIndex {
    callers_by_callee: HashMap<EntityId, Vec<EntityId>>,
    /// Intentionally unpopulated: cloning every edge here duplicated the
    /// forward relation map. `get_callees` returns `None` and callers fall
    /// back to that map, which snapshot views always hold alongside.
    callees_by_caller: HashMap<EntityId, Vec<ResolvedRelation>>,
}

impl QueryOptimizedIndex {
    pub fn from_relation_index(index: &RelationIndex) -> Self {
        Self::from_resolved_map(&index.resolved_relation_index)
    }

    pub fn from_resolved_map(resolved: &DashMap<EntityId, RelationEdgeSet>) -> Self {
        let mut callers_by_callee: HashMap<EntityId, Vec<EntityId>> = HashMap::new();
        let callees_by_caller: HashMap<EntityId, Vec<ResolvedRelation>> = HashMap::new();
        for entry in resolved.iter() {
            let (caller, relations) = entry.pair();
            for rel in &relations.edges {
                if let Some(callee_id) = rel.callee_id {
                    callers_by_callee
                        .entry(callee_id)
                        .or_default()
                        .push(*caller);
                }
            }
        }
        for callers in callers_by_callee.values_mut() {
            callers.sort();
            callers.dedup();
        }
        Self {
            callers_by_callee,
            callees_by_caller,
        }
    }

    /// Build from a compact index without touching `DashMap` locks.
    pub fn from_compact_index(index: &CompactRelationIndex) -> Self {
        let mut callers_by_callee: HashMap<EntityId, Vec<EntityId>> = HashMap::new();
        let callees_by_caller: HashMap<EntityId, Vec<ResolvedRelation>> = HashMap::new();
        for (caller, relations) in &index.resolved_relation_index {
            for rel in &relations.edges {
                if let Some(callee_id) = rel.callee_id {
                    callers_by_callee
                        .entry(callee_id)
                        .or_default()
                        .push(*caller);
                }
            }
        }
        for callers in callers_by_callee.values_mut() {
            callers.sort();
            callers.dedup();
        }
        Self {
            callers_by_callee,
            callees_by_caller,
        }
    }

    pub fn empty() -> Self {
        Self::default()
    }

    /// Always `None` by construction (see the field note): forward edge
    /// lookup is served by the snapshot's forward relation map.
    pub fn get_callees(&self, caller_id: EntityId) -> Option<&Vec<ResolvedRelation>> {
        self.callees_by_caller.get(&caller_id)
    }

    pub fn get_callers(&self, callee_id: EntityId) -> Option<&Vec<EntityId>> {
        self.callers_by_callee.get(&callee_id)
    }
}

#[derive(Debug, Clone, Default)]
pub struct TransitiveFileDeps {
    /// Direct (one-hop) dependents per file, sorted.
    direct_dependents: HashMap<String, Vec<String>>,
    /// Direct (one-hop) dependencies per file, sorted.
    direct_dependencies: HashMap<String, Vec<String>>,
    max_depth: usize,
}

impl TransitiveFileDeps {
    /// Build from a compact index.
    pub fn from_compact_index(index: &CompactRelationIndex, max_depth: usize) -> Self {
        let mut transitive_dependents: HashMap<String, HashSet<String>> = HashMap::new();
        let mut transitive_dependencies: HashMap<String, HashSet<String>> = HashMap::new();

        for file in index.file_records.keys() {
            transitive_dependents.entry(file.clone()).or_default();
            transitive_dependencies.entry(file.clone()).or_default();
        }
        for file in index.dependency_forward.keys() {
            transitive_dependents.entry(file.clone()).or_default();
            transitive_dependencies.entry(file.clone()).or_default();
        }
        for file in index.dependency_reverse.keys() {
            transitive_dependents.entry(file.clone()).or_default();
            transitive_dependencies.entry(file.clone()).or_default();
        }
        for file in index.file_relation_index.keys() {
            transitive_dependents.entry(file.clone()).or_default();
            transitive_dependencies.entry(file.clone()).or_default();
        }

        for (file, deps) in &index.dependency_forward {
            for dep in deps {
                transitive_dependents
                    .entry(dep.clone())
                    .or_default()
                    .insert(file.clone());
                transitive_dependencies
                    .entry(file.clone())
                    .or_default()
                    .insert(dep.clone());
            }
        }

        for (caller_file, relations) in &index.file_relation_index {
            for rel in relations.iter() {
                if let Some(callee_id) = rel.callee_id
                    && let Some(callee_file) = index.entity_file_index.get(&callee_id)
                    && caller_file != callee_file
                {
                    transitive_dependents
                        .entry(callee_file.clone())
                        .or_default()
                        .insert(caller_file.clone());
                    transitive_dependencies
                        .entry(caller_file.clone())
                        .or_default()
                        .insert(callee_file.clone());
                }
            }
        }

        for (caller_id, relations) in &index.resolved_relation_index {
            if let Some(caller_file) = index.entity_file_index.get(caller_id) {
                for rel in relations.iter() {
                    if let Some(callee_id) = rel.callee_id
                        && let Some(callee_file) = index.entity_file_index.get(&callee_id)
                        && caller_file != callee_file
                    {
                        transitive_dependents
                            .entry(callee_file.clone())
                            .or_default()
                            .insert(caller_file.clone());
                        transitive_dependencies
                            .entry(caller_file.clone())
                            .or_default()
                            .insert(callee_file.clone());
                    }
                }
            }
        }

        Self::direct_maps(transitive_dependents, transitive_dependencies, max_depth)
    }

    pub fn from_relation_index(index: &RelationIndex, max_depth: usize) -> Self {
        let mut transitive_dependents: HashMap<String, HashSet<String>> = HashMap::new();
        let mut transitive_dependencies: HashMap<String, HashSet<String>> = HashMap::new();

        for file in index.file_records.read().keys() {
            transitive_dependents.entry(file.clone()).or_default();
            transitive_dependencies.entry(file.clone()).or_default();
        }
        for file in index.dependency_graph.get_all_files() {
            transitive_dependents.entry(file.clone()).or_default();
            transitive_dependencies.entry(file).or_default();
        }
        for entry in index.file_relation_index.iter() {
            let callee_file_key = entry.key().clone();
            transitive_dependents
                .entry(callee_file_key.clone())
                .or_default();
            transitive_dependencies.entry(callee_file_key).or_default();
        }

        for file in index.dependency_graph.get_all_files() {
            for dep in index.dependency_graph.get_dependencies(&file) {
                transitive_dependents
                    .entry(dep.clone())
                    .or_default()
                    .insert(file.clone());
                transitive_dependencies
                    .entry(file.clone())
                    .or_default()
                    .insert(dep.clone());
            }
        }

        for entry in index.file_relation_index.iter() {
            let caller_file = entry.key().clone();
            for rel in entry.value().iter() {
                if let Some(callee_id) = rel.callee_id
                    && let Some(callee_file) =
                        index.entity_file_index.get(&callee_id).map(|v| v.clone())
                    && caller_file != callee_file
                {
                    transitive_dependents
                        .entry(callee_file.clone())
                        .or_default()
                        .insert(caller_file.clone());
                    transitive_dependencies
                        .entry(caller_file.clone())
                        .or_default()
                        .insert(callee_file.clone());
                }
            }
        }

        for entry in index.resolved_relation_index.iter() {
            let caller_id = *entry.key();
            if let Some(caller_file) = index.entity_file_index.get(&caller_id).map(|v| v.clone()) {
                for rel in entry.value().iter() {
                    if let Some(callee_id) = rel.callee_id
                        && let Some(callee_file) =
                            index.entity_file_index.get(&callee_id).map(|v| v.clone())
                        && caller_file != callee_file
                    {
                        transitive_dependents
                            .entry(callee_file.clone())
                            .or_default()
                            .insert(caller_file.clone());
                        transitive_dependencies
                            .entry(caller_file.clone())
                            .or_default()
                            .insert(callee_file);
                    }
                }
            }
        }

        Self::direct_maps(transitive_dependents, transitive_dependencies, max_depth)
    }

    fn direct_maps(
        dependents: HashMap<String, HashSet<String>>,
        dependencies: HashMap<String, HashSet<String>>,
        max_depth: usize,
    ) -> Self {
        fn sorted(map: HashMap<String, HashSet<String>>) -> HashMap<String, Vec<String>> {
            map.into_iter()
                .map(|(file, set)| {
                    let mut neighbors: Vec<String> = set.into_iter().collect();
                    neighbors.sort();
                    (file, neighbors)
                })
                .collect()
        }
        Self {
            direct_dependents: sorted(dependents),
            direct_dependencies: sorted(dependencies),
            max_depth,
        }
    }

    /// Breadth-first closure over one direct-adjacency direction.
    ///
    /// Depth semantics match the former eager propagation exactly: direct
    /// neighbors are depth one and `max_depth` further expansions follow,
    /// so nodes up to `max_depth + 1` hops away are included. Computing
    /// per query keeps resident memory at the direct graph instead of
    /// every file's full closure.
    fn closure(
        direct: &HashMap<String, Vec<String>>,
        file_path: &str,
        max_depth: usize,
    ) -> Vec<String> {
        let mut visited: HashSet<String> = HashSet::from([file_path.to_string()]);
        let mut closure: HashSet<String> = HashSet::new();
        let mut frontier: Vec<String> = Vec::new();
        if let Some(neighbors) = direct.get(file_path) {
            for node in neighbors {
                if visited.insert(node.clone()) {
                    closure.insert(node.clone());
                    frontier.push(node.clone());
                }
            }
        }
        for _ in 0..max_depth {
            if frontier.is_empty() {
                break;
            }
            let mut next = Vec::new();
            for node in frontier {
                if let Some(neighbors) = direct.get(&node) {
                    for neighbor in neighbors {
                        if visited.insert(neighbor.clone()) {
                            closure.insert(neighbor.clone());
                            next.push(neighbor.clone());
                        }
                    }
                }
            }
            frontier = next;
        }
        let mut result: Vec<String> = closure.into_iter().collect();
        result.sort();
        result
    }

    pub fn transitive_dependents_of(&self, file_path: &str) -> Vec<String> {
        Self::closure(&self.direct_dependents, file_path, self.max_depth)
    }

    pub fn transitive_dependencies_of(&self, file_path: &str) -> Vec<String> {
        Self::closure(&self.direct_dependencies, file_path, self.max_depth)
    }

    pub fn empty() -> Self {
        Self::default()
    }
}
