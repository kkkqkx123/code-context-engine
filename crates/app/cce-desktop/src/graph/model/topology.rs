//! Topology indexing.

use std::collections::HashMap;

use cce_api::models::{GraphEdge, GraphNode};
use compograph_graph::NodeIndex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanvasNode {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub file: String,
    pub location: String,
    pub scoped_name: Option<String>,
}

/// One drawable edge, indexed by canvas node position.
#[derive(Debug, Clone, PartialEq)]
pub struct CanvasEdge {
    pub source: usize,
    pub target: usize,
    pub relation: String,
    pub domain: String,
    pub confidence: String,
    pub is_external: bool,
    pub weight: f32,
    pub cfg_condition: Option<String>,
}

/// Node and edge set of one answer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Topology {
    pub(crate) nodes: Vec<CanvasNode>,
    pub(crate) edges: Vec<CanvasEdge>,
    /// Node key (stable id and label) to canvas index.
    pub(crate) index: HashMap<String, usize>,
}

impl Topology {
    /// Builds the topology from a node/edge answer.
    ///
    /// Edges reference nodes by a string key that is the stable id on some
    /// relation families and the label on others, so both keys are indexed.
    /// Edges whose endpoints are missing from the node list are dropped: the
    /// server truncates node lists independently of edge lists, and a dangling
    /// edge would otherwise be drawn to the origin.
    pub fn from_answer(nodes: &[GraphNode], edges: &[GraphEdge]) -> Self {
        let mut index = HashMap::with_capacity(nodes.len() * 2);
        let mut kept = Vec::with_capacity(nodes.len());
        for node in nodes {
            let position = kept.len();
            index.entry(node.id.clone()).or_insert(position);
            index.entry(node.label.clone()).or_insert(position);
            kept.push(CanvasNode {
                id: node.id.clone(),
                label: node.label.clone(),
                kind: node.kind.clone(),
                file: node.source_file.clone(),
                location: node.source_location.clone(),
                scoped_name: node.scoped_name.clone(),
            });
        }

        let mut seen: HashMap<(usize, usize, &str), ()> = HashMap::new();
        let mut kept_edges = Vec::with_capacity(edges.len());
        for edge in edges {
            let (Some(&source), Some(&target)) = (index.get(&edge.source), index.get(&edge.target))
            else {
                continue;
            };
            // Parallel edges of the same relation carry no extra information
            // for the layout and only stack drawing work, so they collapse.
            if seen
                .insert((source, target, edge.relation.as_str()), ())
                .is_some()
            {
                continue;
            }
            kept_edges.push(CanvasEdge {
                source,
                target,
                relation: edge.relation.clone(),
                domain: edge.domain.clone(),
                confidence: edge.confidence.clone(),
                is_external: edge.is_external,
                weight: edge.weight,
                cfg_condition: edge.cfg_condition.clone(),
            });
        }

        Self {
            nodes: kept,
            edges: kept_edges,
            index,
        }
    }

    /// Keep the `max` most connected nodes and the edges between them.
    ///
    /// Degree is computed before the cut, so a hub that only touches dropped
    /// leaves survives with its remaining edges; edges crossing the cut are
    /// removed rather than drawn to a node that no longer exists. Returns the
    /// number of dropped nodes so the panel can say so instead of silently
    /// showing a partial answer.
    pub fn capped(self, max: usize) -> (Self, usize) {
        if self.nodes.len() <= max {
            return (self, 0);
        }
        let degrees = self.degrees();
        let mut ranked: Vec<usize> = (0..self.nodes.len()).collect();
        ranked.sort_unstable_by(|left, right| {
            degrees[*right]
                .cmp(&degrees[*left])
                .then_with(|| left.cmp(right))
        });
        ranked.truncate(max);
        let mut remap = HashMap::with_capacity(ranked.len());
        for (next, old) in ranked.iter().enumerate() {
            remap.insert(*old, next);
        }
        let dropped = self.nodes.len() - ranked.len();
        let nodes: Vec<CanvasNode> = ranked.iter().map(|old| self.nodes[*old].clone()).collect();
        let edges = self
            .edges
            .iter()
            .filter_map(|edge| {
                Some(CanvasEdge {
                    source: *remap.get(&edge.source)?,
                    target: *remap.get(&edge.target)?,
                    relation: edge.relation.clone(),
                    domain: edge.domain.clone(),
                    confidence: edge.confidence.clone(),
                    is_external: edge.is_external,
                    weight: edge.weight,
                    cfg_condition: edge.cfg_condition.clone(),
                })
            })
            .collect();
        let mut index = HashMap::with_capacity(nodes.len() * 2);
        for (position, node) in nodes.iter().enumerate() {
            index.entry(node.id.clone()).or_insert(position);
            index.entry(node.label.clone()).or_insert(position);
        }
        (
            Self {
                nodes,
                edges,
                index,
            },
            dropped,
        )
    }

    pub fn nodes(&self) -> &[CanvasNode] {
        &self.nodes
    }

    pub fn edges(&self) -> &[CanvasEdge] {
        &self.edges
    }

    /// Degree of every node, counting a self loop once.
    pub fn degrees(&self) -> Vec<usize> {
        let mut degrees = vec![0usize; self.nodes.len()];
        for edge in &self.edges {
            degrees[edge.source] += 1;
            if edge.target != edge.source {
                degrees[edge.target] += 1;
            }
        }
        degrees
    }

    /// Compressed identifier list the paint plans work with.
    pub fn ids(&self) -> Vec<NodeIndex> {
        (0..self.nodes.len()).map(NodeIndex::new).collect()
    }

    /// Endpoint pairs matching [`Self::ids`].
    pub fn pairs(&self) -> Vec<(NodeIndex, NodeIndex)> {
        self.edges
            .iter()
            .map(|edge| (NodeIndex::new(edge.source), NodeIndex::new(edge.target)))
            .collect()
    }

    /// First edge between two canvas nodes, if any.
    ///
    /// Parallel edges of different relations share a pair; the canvas
    /// styles the pair once, so the first stored edge decides.
    pub fn edge_between(&self, source: usize, target: usize) -> Option<&CanvasEdge> {
        self.edges
            .iter()
            .find(|edge| edge.source == source && edge.target == target)
    }
}
