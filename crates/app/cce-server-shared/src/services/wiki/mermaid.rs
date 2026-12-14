//! Mermaid skeleton rendering.

use super::selection::*;
use super::types::*;
use std::collections::{BTreeMap, BTreeSet};

pub fn mermaid_file_graph(nodes: &[String], edges: &[(String, String)]) -> (String, bool) {
    let mut ids: BTreeMap<&str, String> = BTreeMap::new();
    for (index, path) in nodes.iter().enumerate() {
        ids.insert(path.as_str(), format!("n{index}"));
    }
    let mut out = String::from("graph LR\n");
    let mut emitted = 0usize;
    let mut truncated = false;
    for (from, to) in edges {
        let (Some(from_id), Some(to_id)) = (ids.get(from.as_str()), ids.get(to.as_str())) else {
            continue;
        };
        if emitted >= MAX_MERMAID_EDGES {
            out.push_str(&format!("%% edges truncated at {MAX_MERMAID_EDGES}\n"));
            truncated = true;
            break;
        }
        out.push_str(&format!(
            "  {from_id}[\"{}\"] --> {to_id}[\"{}\"]\n",
            from.replace('"', "'"),
            to.replace('"', "'")
        ));
        emitted += 1;
    }
    (out, truncated)
}

/// Deterministic Mermaid skeleton of a module-level dependency graph.
///
/// Returns the skeleton text and whether the edge cap was reached.
pub fn mermaid_module_graph(edges: &[(String, String)]) -> (String, bool) {
    let mut modules: BTreeSet<String> = BTreeSet::new();
    let mut module_edges: BTreeSet<(String, String)> = BTreeSet::new();
    for (from, to) in edges {
        let from_module = module_of(from);
        let to_module = module_of(to);
        if from_module == to_module {
            continue;
        }
        modules.insert(from_module.clone());
        modules.insert(to_module.clone());
        module_edges.insert((from_module, to_module));
    }
    let ids: BTreeMap<&str, String> = modules
        .iter()
        .enumerate()
        .map(|(index, name)| (name.as_str(), format!("m{index}")))
        .collect();
    let mut out = String::from("graph LR\n");
    for (index, name) in modules.iter().enumerate() {
        out.push_str(&format!("  m{index}[\"{}\"]\n", name.replace('"', "'")));
    }
    let mut emitted = 0usize;
    let mut truncated = false;
    for (from, to) in &module_edges {
        if emitted >= MAX_MERMAID_EDGES {
            out.push_str(&format!("%% edges truncated at {MAX_MERMAID_EDGES}\n"));
            truncated = true;
            break;
        }
        let (Some(from_id), Some(to_id)) = (ids.get(from.as_str()), ids.get(to.as_str())) else {
            continue;
        };
        out.push_str(&format!("  {from_id} --> {to_id}\n"));
        emitted += 1;
    }
    (out, truncated)
}

/// Cap a weight-sorted cross-community edge list at the export limit.
///
/// Returns the kept edges and whether the cap was reached, so callers can
/// report partial cross-community data instead of silently dropping it.
pub(crate) fn truncate_community_edges(
    mut edges: Vec<cce_api::models::WikiCommunityEdge>,
) -> (Vec<cce_api::models::WikiCommunityEdge>, bool) {
    let truncated = edges.len() > MAX_WCP_COMMUNITY_EDGES;
    edges.truncate(MAX_WCP_COMMUNITY_EDGES);
    (edges, truncated)
}
