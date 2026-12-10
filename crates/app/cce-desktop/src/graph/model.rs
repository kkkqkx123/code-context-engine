//! Canvas-side topology: the payload of one graph answer, indexed for drawing.
//!
//! The desktop canvas consumes answers that already carry nodes and edges
//! (neighbourhood, path, explicit subgraph). Everything here is pure data so
//! it can be unit tested without a window: the paint layer only reads it.

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use cce_api::models::{GraphEdge, GraphNode};
use compograph_graph::{AdjacencySnapshot, FixedNodes, NodeIndex, Positions};
use compograph_layout::{
    BreadthFirstLayout, BreadthFirstOptions, ForceLayout, ForceOptions, GridLayout, LayoutEngine,
    RadialLayout,
};
use compograph_render::{ArrowKind, Camera, NodeShape, graph_bounds, world_viewport_rect};
use compograph_types::{Point2, Rect, Vec2};

/// Default node ceiling for one canvas.
///
/// The graph panel's `limit` input usually stays at 200; the ceiling keeps a
/// pasted larger limit from turning a quick look into thousands of layouts.
pub const DEFAULT_MAX_NODES: usize = 200;

/// Hard bounds for the configurable node ceiling.
///
/// The lower bound keeps a fitted picture readable; the upper bound lines up
/// with the background layout driver, beyond which a synchronous first frame
/// would block the interface thread.
pub const MIN_GRAPH_NODES: usize = 50;
/// Largest answer the canvas lays out synchronously.
pub const MAX_GRAPH_NODES: usize = 2000;

/// Node count above which the minimap appears even on a fitted view.
///
/// Fitted answers at the default ceiling stay minimap-free; larger answers
/// gain the overview regardless of zoom.
pub const MINIMAP_NODE_THRESHOLD: usize = 300;

/// Minimap footprint in the bottom-right corner, in logical pixels.
pub const MINIMAP_WIDTH: f32 = 140.0;
pub const MINIMAP_HEIGHT: f32 = 100.0;
/// Margin between the minimap panel and the canvas edges.
pub const MINIMAP_MARGIN: f32 = 12.0;
/// Model-space padding around the graph bounds shared by the forward and
/// inverse minimap mapping, matching the painter call.
pub const MINIMAP_PAD: f32 = 4.0;
/// Model-space extent of a node body used for minimap thumbnails.
pub const MINIMAP_NODE_SIDE: f32 = NODE_HALF_EXTENT * 2.0;

/// Node count above which force layouts refine in the background.
///
/// The synchronous first frame stays responsive up to this size; larger
/// answers paint the fast tiers first and converge through write-backs.
pub const BACKGROUND_REFINE_THRESHOLD: usize = 300;
/// Starting temperature of a background refinement run.
///
/// The synchronous first frame already cooled from the default start, so a
/// fresh background simulation restarting there would scatter the settled
/// arrangement before converging again. Starting near-settled keeps the
/// refinement converging instead of jumping; physics otherwise match.
pub const BACKGROUND_INITIAL_TEMP: f32 = 16.0;
/// Force iterations per background chunk between write-backs.
pub const BACKGROUND_CHUNK_ITERATIONS: usize = 25;
/// Upper bound on background chunks per answer, stopping runaway refinement.
pub const BACKGROUND_MAX_CHUNKS: usize = 16;

/// True when a force answer is large enough to refine off the UI thread.
///
/// Radial and grid placements are single-pass by construction, so only
/// force-directed runs pay for background convergence.
pub fn should_refine_background(count: usize, kind: LayoutKind) -> bool {
    matches!(kind, LayoutKind::Force) && count > BACKGROUND_REFINE_THRESHOLD
}

/// Panel rectangle of the minimap overview inside a viewport.
pub fn minimap_panel_rect(viewport: Vec2) -> Rect {
    Rect::new(
        Point2::new(
            (viewport.x - MINIMAP_WIDTH - MINIMAP_MARGIN).max(0.0),
            (viewport.y - MINIMAP_HEIGHT - MINIMAP_MARGIN).max(0.0),
        ),
        Vec2::new(MINIMAP_WIDTH, MINIMAP_HEIGHT),
    )
}

/// Model-space point under a minimap panel point, inverting the painter map.
///
/// The forward map (`build_minimap`) projects model space into the panel
/// through the graph bounds, so the inverse reuses the same scale and base.
/// An empty position set has no mapping and yields nothing.
pub fn minimap_world_at(
    point: Point2,
    panel: Rect,
    positions: &Positions,
    node_side: f32,
    pad: f32,
) -> Option<Point2> {
    if positions.is_empty() {
        return None;
    }
    let graph =
        graph_bounds(positions, pad).unwrap_or(Rect::new(Point2::ZERO, Vec2::new(1.0, 1.0)));
    if graph.size.x <= 0.0 || graph.size.y <= 0.0 {
        return None;
    }
    let mut scale = (panel.size.x / graph.size.x).min(panel.size.y / graph.size.y);
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let thumb = (node_side * scale).max(1.0);
    let usable = Vec2::new(
        (panel.size.x - thumb).max(1.0),
        (panel.size.y - thumb).max(1.0),
    );
    scale = (usable.x / graph.size.x).min(usable.y / graph.size.y);
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let used = Vec2::new(graph.size.x * scale, graph.size.y * scale);
    let base = Point2::new(
        panel.origin.x + (panel.size.x - used.x) * 0.5,
        panel.origin.y + (panel.size.y - used.y) * 0.5,
    );
    // Panel margins map outside the graph; clamping keeps a click on the
    // empty rim from throwing the viewport onto empty space.
    let world = Point2::new(
        graph.origin.x + (point.x - base.x) / scale,
        graph.origin.y + (point.y - base.y) / scale,
    );
    Some(Point2::new(
        world.x.clamp(graph.origin.x, graph.origin.x + graph.size.x),
        world.y.clamp(graph.origin.y, graph.origin.y + graph.size.y),
    ))
}

/// Maximum community rows shown in the panel legend; the remainder folds
/// into a trailing count so a fragmented partition cannot explode the panel.
pub const LEGEND_MAX_COMMUNITIES: usize = 6;

/// Minimum members for a community to paint.
///
/// Singleton communities carry no grouping information; giving each a
/// saturated fill turns the canvas into confetti, so they fall back to the
/// type palette while real communities keep their colour, box and legend row.
pub const MIN_COMMUNITY_SIZE: usize = 2;

/// Clamps a raw ceiling into the supported range so a stray settings value
/// or a pasted input can never collapse the picture or stall layout.
pub fn clamp_limit(raw: usize) -> usize {
    raw.clamp(MIN_GRAPH_NODES, MAX_GRAPH_NODES)
}

/// One drawable node, carrying the fields the inspector shows.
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
    nodes: Vec<CanvasNode>,
    edges: Vec<CanvasEdge>,
    /// Node key (stable id and label) to canvas index.
    index: HashMap<String, usize>,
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

/// Layout families the canvas offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LayoutKind {
    /// Force-directed: shows clusters and hubs, the useful default for code
    /// graphs where fan-in and fan-out are the question.
    #[default]
    Force,
    /// Concentric rings by degree: reads like a dependency depth chart.
    Radial,
    /// Layered by graph distance: reads like a call chain flowing downward.
    Hierarchy,
    /// Regular grid: the only deterministic ordering when nothing else reads.
    Grid,
}

impl LayoutKind {
    /// Every layout, in display order.
    pub const ALL: [Self; 4] = [Self::Force, Self::Hierarchy, Self::Radial, Self::Grid];

    /// Catalogue key for the layout name.
    pub fn key(self) -> &'static str {
        match self {
            Self::Force => "graph.layout.force",
            Self::Hierarchy => "graph.layout.hierarchy",
            Self::Radial => "graph.layout.radial",
            Self::Grid => "graph.layout.grid",
        }
    }

    /// Runs the layout over the whole topology.
    ///
    /// `previous` seeds the run so a dragged arrangement survives a layout
    /// switch instead of snapping back; `fixed` pins the dragged nodes while
    /// their surroundings settle. Force shortens its synchronous run on
    /// large answers so the first frame stays responsive.
    pub fn compute(
        self,
        topology: &Topology,
        previous: &Positions,
        fixed: &FixedNodes,
    ) -> Positions {
        let ids = topology.ids();
        let snapshot = AdjacencySnapshot::from_parts(ids.clone(), topology.pairs());
        // A fresh answer has no history to seed from; the spiral keeps the
        // first force frame spread instead of stacked at the origin.
        let seeded;
        let previous = if previous.is_empty() && !ids.is_empty() && matches!(self, Self::Force) {
            seeded = spiral_seed(&ids);
            &seeded
        } else {
            previous
        };
        match self {
            Self::Force => {
                let count = topology.nodes.len();
                let iterations = if count <= 300 {
                    500
                } else if count <= 800 {
                    200
                } else {
                    80
                };
                ForceLayout::with_options(ForceOptions {
                    iterations,
                    ..ForceOptions::default()
                })
                .layout(&snapshot, previous, fixed)
            }
            Self::Radial => RadialLayout::new(Point2::ZERO).layout(&snapshot, previous, fixed),
            Self::Hierarchy => {
                let side = (topology.nodes.len() as f32).sqrt().ceil().max(1.0);
                let extent = side * 120.0;
                BreadthFirstLayout::with_options(BreadthFirstOptions {
                    center: Point2::ZERO,
                    width: extent,
                    height: extent,
                    directed: true,
                    ..BreadthFirstOptions::default()
                })
                .layout(&snapshot, previous, fixed)
            }
            Self::Grid => {
                let side = (topology.nodes.len() as f32).sqrt().ceil().max(1.0);
                let extent = side * 120.0;
                GridLayout::new(Point2::ZERO, extent, extent).layout(&snapshot, previous, fixed)
            }
        }
    }
}

/// Golden-angle spiral seed for a fresh force run.
///
/// Spreading nodes before physics keeps overlap tests from starting at
/// near-zero distance, so the first frame never stacks all nodes at the
/// origin. The layout still settles the same neighbourhoods afterwards.
pub fn spiral_seed(ids: &[NodeIndex]) -> Positions {
    let mut seeded = Positions::with_capacity(ids.len());
    for (position, id) in ids.iter().enumerate() {
        let radius = 30.0 * (position as f32).sqrt();
        let angle = position as f32 * 2.4;
        seeded.insert(*id, Point2::new(radius * angle.cos(), radius * angle.sin()));
    }
    seeded
}

/// True when dragged pins survive a switch to `kind`.
///
/// Radial and grid placements are deterministic by construction, so a pin
/// would silently break their geometry; switching there clears the pins.
/// Hierarchy keeps pins: the engine holds fixed nodes at their position.
pub fn pins_survive_layout(kind: LayoutKind) -> bool {
    matches!(kind, LayoutKind::Force | LayoutKind::Hierarchy)
}

/// Half extent of a node body in world units, matching the paint plan.
pub const NODE_HALF_EXTENT: f32 = 12.0;

/// Tolerance in world units applied on top of the body when picking.
pub const PICK_TOLERANCE: f32 = 6.0;

/// Nearest node under a world-space point.
///
/// Picking is nearest-centre within the body plus tolerance instead of a
/// shape test: at the zoom levels a code graph is readable at, the shapes are
/// a few pixels wide and a shape test would make thin nodes unclickable.
pub fn hit_test(topology: &Topology, positions: &Positions, world: Point2) -> Option<usize> {
    let mut best: Option<(usize, f32)> = None;
    for index in 0..topology.nodes.len() {
        let Some(center) = positions.get(&NodeIndex::new(index)).copied() else {
            continue;
        };
        let dx = center.x - world.x;
        let dy = center.y - world.y;
        if dx.abs() > NODE_HALF_EXTENT + PICK_TOLERANCE
            || dy.abs() > NODE_HALF_EXTENT + PICK_TOLERANCE
        {
            continue;
        }
        let distance = dx * dx + dy * dy;
        if best.is_none_or(|(_, current)| distance < current) {
            best = Some((index, distance));
        }
    }
    best.map(|(index, _)| index)
}

/// Frames every node inside the viewport, keeping a fixed margin.
///
/// An empty position set leaves the camera untouched so clearing an answer
/// never collapses the view to the origin.
pub fn fit_camera(
    camera: &mut compograph_render::Camera,
    positions: &Positions,
    viewport: compograph_types::Vec2,
    padding: f32,
) -> bool {
    let Some(bounds) = compograph_render::graph_bounds(positions, 0.0) else {
        return false;
    };
    camera.fit_to_bounds(bounds, viewport, padding);
    true
}

/// Short category name of an entity kind, reusing the palette slot names.
///
/// The canvas subtitle will read this once the host entry accepts rich node
/// content; until then the mapping stays ready without a second token set.
pub fn kind_short_name(kind: &str) -> &'static str {
    let kind = kind.to_ascii_lowercase();
    if kind.contains("func") || kind.contains("method") || kind.contains("call") {
        "callable"
    } else if kind.contains("trait") || kind.contains("interface") || kind.contains("contract") {
        "contract"
    } else if kind.contains("type")
        || kind.contains("class")
        || kind.contains("struct")
        || kind.contains("enum")
        || kind.contains("union")
    {
        "type"
    } else if kind.contains("const")
        || kind.contains("field")
        || kind.contains("var")
        || kind.contains("value")
        || kind.contains("property")
    {
        "value"
    } else if kind.contains("module")
        || kind.contains("file")
        || kind.contains("package")
        || kind.contains("namespace")
    {
        "container"
    } else {
        "node"
    }
}

/// Weight multiplier of an edge confidence, discounting weak evidence.
///
/// Explicitly extracted relations count fully; inferred and external links
/// contribute half so they cannot glue unrelated clusters together.
pub fn confidence_discount(confidence: &str) -> f32 {
    if confidence.eq_ignore_ascii_case("extracted") {
        1.0
    } else {
        0.5
    }
}

/// Opacity factor and line width for an edge confidence.
///
/// Extracted relations stay fully opaque at the regular width; inferred ones
/// fade; anything weaker fades further and narrows. Selection dimming
/// multiplies on top of the factor.
pub fn confidence_style(confidence: &str) -> (f32, f32) {
    if confidence.eq_ignore_ascii_case("extracted") {
        (1.0, 1.2)
    } else if confidence.eq_ignore_ascii_case("inferred") {
        (0.6, 1.0)
    } else {
        (0.4, 0.8)
    }
}

/// Relation domains in display order, shared with the web canvas.
///
/// The backend sends the authoritative domain per edge; the inference below
/// only covers payloads that omit it.
pub const DOMAIN_ORDER: [&str; 6] = [
    "call",
    "dependency",
    "structural",
    "reference",
    "template",
    "other",
];

/// Normalizes a raw domain string to the shared vocabulary.
pub fn normalize_domain(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "call" => "call",
        "dependency" => "dependency",
        "structural" => "structural",
        "reference" => "reference",
        "template" => "template",
        _ => "other",
    }
}

/// Infers a domain from the relation string for payloads without one.
fn infer_domain_from_relation(relation: &str) -> &'static str {
    let value = relation.trim();
    if value.starts_with("call.") {
        return "call";
    }
    if value.starts_with("dependency.") {
        return "dependency";
    }
    match value {
        "inheritance"
        | "implementation"
        | "trait_bound"
        | "trait_inheritance"
        | "protocol_implementation"
        | "contains"
        | "impl_association"
        | "embedding"
        | "mixin" => "structural",
        "contains.element" | "reference.template" | "parameter.binding" | "callback.event" => {
            "template"
        }
        "type_reference" | "field_access" => "reference",
        _ => "other",
    }
}

/// Resolves an edge domain, trusting the backend field first.
pub fn edge_domain(domain: &str, relation: &str) -> &'static str {
    if !domain.trim().is_empty() && normalize_domain(domain) != "other" {
        return normalize_domain(domain);
    }
    if domain.trim().eq_ignore_ascii_case("other") {
        return "other";
    }
    infer_domain_from_relation(relation)
}

/// Stroke colour of a domain, shared with the web canvas palette.
pub fn domain_tint(domain: &str, relation: &str) -> u32 {
    match edge_domain(domain, relation) {
        "call" => 0x2563eb,
        "dependency" => 0x737373,
        "structural" => 0x8b5cf6,
        "reference" => 0x0d9488,
        "template" => 0xd97706,
        _ => 0xbe1234,
    }
}

/// Dash pattern of a domain for solid-confidence edges.
///
/// Confidence dashing wins when the evidence is weak; this only textures
/// fully extracted edges so dependency and reference links keep reading.
pub fn domain_dash(domain: &str, relation: &str) -> Option<(f32, f32)> {
    match edge_domain(domain, relation) {
        "dependency" => Some((6.0, 4.0)),
        "reference" => Some((2.0, 3.0)),
        _ => None,
    }
}

/// Arrowhead of a domain; template uses a dot, other a vee, rest a triangle.
pub fn domain_arrow(domain: &str, relation: &str) -> ArrowKind {
    match edge_domain(domain, relation) {
        "template" => ArrowKind::Dot,
        "other" => ArrowKind::Vee,
        _ => ArrowKind::Triangle,
    }
}

/// Line width from the structural bearing, shared with the web mapping.
///
/// The backend scales the relation strength by call-site fan-in; a missing
/// or out-of-range weight clamps to the same span the web canvas uses.
pub fn weight_width(weight: f32) -> f32 {
    const MIN_WEIGHT: f32 = 0.3;
    const MAX_WEIGHT: f32 = 4.0;
    const MIN_WIDTH: f32 = 1.0;
    const MAX_WIDTH: f32 = 4.5;
    if !weight.is_finite() {
        return 1.0;
    }
    let clamped = weight.clamp(MIN_WEIGHT, MAX_WEIGHT);
    MIN_WIDTH + (clamped - MIN_WEIGHT) / (MAX_WEIGHT - MIN_WEIGHT) * (MAX_WIDTH - MIN_WIDTH)
}

/// Extra opacity factor for conditional and external edges.
///
/// A guarded edge only exists under its predicate, so it fades; an edge
/// leaving the project fades unless its confidence already says so.
pub fn edge_attenuation(confidence: &str, is_external: bool, has_cfg: bool) -> f32 {
    let mut factor = 1.0;
    if has_cfg {
        factor *= 0.45;
    }
    if is_external && !confidence.eq_ignore_ascii_case("external") {
        factor *= 0.6;
    }
    factor
}

/// Body shape of an entity kind, shared with the web silhouette vocabulary.
///
/// External entities keep the diamond; unclassified ones the pentagon so
/// they never share a silhouette with a classified value.
pub fn node_shape(kind: &str) -> NodeShape {
    if kind.eq_ignore_ascii_case("external") {
        return NodeShape::Diamond;
    }
    match kind_short_name(kind) {
        "callable" => NodeShape::RoundedRect,
        "type" => NodeShape::Square,
        "contract" => NodeShape::Hexagon,
        "value" => NodeShape::Ellipse,
        "container" => NodeShape::Octagon,
        _ => NodeShape::Pentagon,
    }
}

/// True when a label passes the canvas search.
///
/// Short needles disable filtering so typing never blanks the picture.
pub fn matches_search(label: &str, needle: &str) -> bool {
    let needle = needle.trim();
    if needle.len() < 2 {
        return true;
    }
    label
        .to_ascii_lowercase()
        .contains(&needle.to_ascii_lowercase())
}

/// True when an edge domain stays visible under the active filter.
pub fn domain_visible(domain: &str, relation: &str, visible: &[String]) -> bool {
    let resolved = edge_domain(domain, relation);
    visible
        .iter()
        .any(|entry| entry.eq_ignore_ascii_case(resolved))
}

/// True when a node id or label belongs to a highlight set.
pub fn in_highlight_set(id: &str, label: &str, set: &[String]) -> bool {
    set.iter().any(|entry| entry == id || entry == label)
}

/// One detected community: its compact id, its hub node and its size.
///
/// The hub is the highest-degree member, so the community title stays
/// deterministic without involving a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommunityInfo {
    pub id: usize,
    pub hub: usize,
    pub size: usize,
}

impl Topology {
    /// Content hash of the answer, keying the cached partition.
    ///
    /// The same answer reached through another tab reuses the cached
    /// communities instead of re-running the propagation.
    pub fn fingerprint(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.nodes.len().hash(&mut hasher);
        for node in &self.nodes {
            node.id.hash(&mut hasher);
            node.label.hash(&mut hasher);
            node.kind.hash(&mut hasher);
        }
        self.edges.len().hash(&mut hasher);
        for edge in &self.edges {
            edge.source.hash(&mut hasher);
            edge.target.hash(&mut hasher);
            edge.relation.hash(&mut hasher);
            edge.domain.hash(&mut hasher);
            edge.confidence.hash(&mut hasher);
            edge.weight.to_bits().hash(&mut hasher);
            edge.cfg_condition.hash(&mut hasher);
        }
        hasher.finish()
    }

    /// Community id per node from deterministic label propagation.
    ///
    /// Nodes start from their own index and iteratively adopt the
    /// strongest-weighted neighbour community; ties break towards the
    /// smallest community id and nodes are visited in index order, so the
    /// result is fully deterministic. Edge weights multiply the stored
    /// weight by the confidence discount, and the graph is treated as
    /// undirected. Oversized groups are split once on their induced subgraph.
    /// Ids are compacted largest-group-first with a member-lexical tiebreak,
    /// matching the backend partition ordering.
    pub fn communities(&self) -> Vec<usize> {
        let count = self.nodes.len();
        if count == 0 {
            return Vec::new();
        }
        let mut adjacency: Vec<Vec<(usize, f32)>> = vec![Vec::new(); count];
        for edge in &self.edges {
            if edge.source >= count || edge.target >= count {
                continue;
            }
            let weight = edge.weight.max(0.0) * confidence_discount(&edge.confidence);
            if weight <= 0.0 || !weight.is_finite() {
                continue;
            }
            if edge.source == edge.target {
                continue;
            }
            adjacency[edge.source].push((edge.target, weight));
            adjacency[edge.target].push((edge.source, weight));
        }
        let labels = Self::propagate(&adjacency);
        let mut grouped: HashMap<usize, Vec<usize>> = HashMap::new();
        for (node, label) in labels.into_iter().enumerate() {
            grouped.entry(label).or_default().push(node);
        }
        let max_size = 10usize.max(((count as f64) * 0.25) as usize);
        let mut groups: Vec<Vec<usize>> = Vec::with_capacity(grouped.len());
        for (_, members) in grouped {
            if members.len() > max_size {
                let split = Self::split_members(&members, &adjacency);
                if split.len() > 1 {
                    groups.extend(split);
                    continue;
                }
            }
            groups.push(members);
        }
        for group in &mut groups {
            group.sort_unstable();
        }
        groups.sort_by(|left, right| {
            right.len().cmp(&left.len()).then_with(|| {
                let left_key: Vec<&str> = left
                    .iter()
                    .map(|node| self.nodes[*node].id.as_str())
                    .collect();
                let right_key: Vec<&str> = right
                    .iter()
                    .map(|node| self.nodes[*node].id.as_str())
                    .collect();
                left_key.cmp(&right_key)
            })
        });
        let mut assignment = vec![0usize; count];
        for (id, members) in groups.iter().enumerate() {
            for node in members {
                assignment[*node] = id;
            }
        }
        assignment
    }

    fn propagate(adjacency: &[Vec<(usize, f32)>]) -> Vec<usize> {
        let count = adjacency.len();
        let mut labels: Vec<usize> = (0..count).collect();
        for _ in 0..20 {
            let mut changed = false;
            for node in 0..count {
                if adjacency[node].is_empty() {
                    continue;
                }
                let mut masses: HashMap<usize, f32> = HashMap::new();
                for (neighbour, weight) in &adjacency[node] {
                    *masses.entry(labels[*neighbour]).or_insert(0.0) += *weight;
                }
                let mut best_label = labels[node];
                let mut best_mass = f32::NEG_INFINITY;
                for (label, mass) in masses {
                    if mass > best_mass || (mass == best_mass && label < best_label) {
                        best_mass = mass;
                        best_label = label;
                    }
                }
                if best_label != labels[node] {
                    labels[node] = best_label;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        labels
    }

    fn split_members(members: &[usize], adjacency: &[Vec<(usize, f32)>]) -> Vec<Vec<usize>> {
        if members.len() < 2 {
            return vec![members.to_vec()];
        }
        let inside: HashMap<usize, usize> = members
            .iter()
            .enumerate()
            .map(|(next, node)| (*node, next))
            .collect();
        let mut sub: Vec<Vec<(usize, f32)>> = vec![Vec::new(); members.len()];
        let mut has_edge = false;
        for (next, node) in members.iter().enumerate() {
            for (neighbour, weight) in &adjacency[*node] {
                if let Some(sub_index) = inside.get(neighbour) {
                    sub[next].push((*sub_index, *weight));
                    has_edge = true;
                }
            }
        }
        if !has_edge {
            return members.iter().map(|node| vec![*node]).collect();
        }
        let labels = Self::propagate(&sub);
        let mut grouped: HashMap<usize, Vec<usize>> = HashMap::new();
        for (next, label) in labels.into_iter().enumerate() {
            grouped.entry(label).or_default().push(members[next]);
        }
        if grouped.len() <= 1 {
            return vec![members.to_vec()];
        }
        grouped.into_values().collect()
    }

    /// One entry per community holding its hub and size, in id order.
    ///
    /// The hub is the highest-degree member with index order breaking ties,
    /// so the container title derived from it never wobbles between runs.
    pub fn community_summary(&self, assignment: &[usize]) -> Vec<CommunityInfo> {
        if assignment.len() != self.nodes.len() {
            return Vec::new();
        }
        let degrees = self.degrees();
        let mut members: HashMap<usize, Vec<usize>> = HashMap::new();
        for (node, community) in assignment.iter().enumerate() {
            members.entry(*community).or_default().push(node);
        }
        let mut summary: Vec<CommunityInfo> = members
            .into_iter()
            .map(|(id, mut nodes)| {
                nodes.sort_unstable_by(|left, right| {
                    degrees[*right]
                        .cmp(&degrees[*left])
                        .then_with(|| left.cmp(right))
                });
                let hub = nodes[0];
                CommunityInfo {
                    id,
                    hub,
                    size: nodes.len(),
                }
            })
            .collect();
        summary.sort_unstable_by_key(|info| info.id);
        summary
    }
}

/// True when the minimap overview should be shown.
///
/// Large answers always gain the overview; smaller ones show it once the
/// fitted bounds escape the viewport through zoom or pan. Fitted answers at
/// the default ceiling stay minimap-free.
pub fn minimap_visible(positions: &Positions, camera: &Camera, viewport: Vec2) -> bool {
    if positions.len() > MINIMAP_NODE_THRESHOLD {
        return true;
    }
    let Some(bounds) = graph_bounds(positions, 0.0) else {
        return false;
    };
    let view = world_viewport_rect(camera, viewport);
    let far = Point2::new(
        bounds.origin.x + bounds.size.x,
        bounds.origin.y + bounds.size.y,
    );
    let view_far = Point2::new(view.origin.x + view.size.x, view.origin.y + view.size.y);
    bounds.origin.x < view.origin.x
        || bounds.origin.y < view.origin.y
        || far.x > view_far.x
        || far.y > view_far.y
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, label: &str, kind: &str) -> GraphNode {
        GraphNode {
            id: id.to_string(),
            label: label.to_string(),
            kind: kind.to_string(),
            source_file: format!("src/{label}.rs"),
            source_location: "1:1".to_string(),
            scoped_name: None,
            signature: None,
        }
    }

    fn edge(source: &str, target: &str, relation: &str) -> GraphEdge {
        GraphEdge {
            source: source.to_string(),
            target: target.to_string(),
            relation: relation.to_string(),
            domain: "call".to_string(),
            confidence: "extracted".to_string(),
            call_context: None,
            is_external: false,
            weight: 1.0,
            cfg_condition: None,
            callsite: None,
            edge_id: format!("{source}->{target}:{relation}"),
        }
    }

    #[test]
    fn edges_resolve_through_ids_and_labels() {
        let nodes = [
            node("sym:1", "alpha", "function"),
            node("sym:2", "beta", "method"),
        ];
        // Both spellings resolve to the same pair, so the relation differs to
        // keep them apart; identical relations collapse on purpose.
        let edges = [
            edge("sym:1", "beta", "calls"),
            edge("alpha", "sym:2", "references"),
        ];
        let topology = Topology::from_answer(&nodes, &edges);
        assert_eq!(topology.nodes().len(), 2);
        assert_eq!(topology.edges().len(), 2);
        for edge in topology.edges() {
            assert_eq!(edge.source, 0);
            assert_eq!(edge.target, 1);
        }
    }

    #[test]
    fn dangling_and_duplicate_edges_are_dropped() {
        let nodes = [
            node("a", "alpha", "function"),
            node("b", "beta", "function"),
        ];
        let edges = [
            edge("a", "b", "calls"),
            edge("a", "b", "calls"),
            edge("a", "missing", "calls"),
        ];
        let topology = Topology::from_answer(&nodes, &edges);
        assert_eq!(topology.edges().len(), 1);
    }

    #[test]
    fn degrees_count_a_self_loop_once() {
        let nodes = [
            node("a", "alpha", "function"),
            node("b", "beta", "function"),
        ];
        let edges = [
            edge("a", "a", "recurses"),
            edge("a", "b", "calls"),
            edge("b", "a", "calls"),
        ];
        let topology = Topology::from_answer(&nodes, &edges);
        // The self loop touches its node once, so `alpha` counts three.
        assert_eq!(topology.degrees(), vec![3, 2]);
    }

    #[test]
    fn opposite_edges_are_kept_apart() {
        let nodes = [
            node("a", "alpha", "function"),
            node("b", "beta", "function"),
        ];
        let edges = [edge("a", "b", "calls"), edge("b", "a", "calls")];
        let topology = Topology::from_answer(&nodes, &edges);
        assert_eq!(topology.edges().len(), 2);
        assert_eq!(topology.degrees(), vec![2, 2]);
    }

    #[test]
    fn every_layout_positions_every_node() {
        let nodes = [
            node("a", "alpha", "function"),
            node("b", "beta", "function"),
            node("c", "gamma", "function"),
        ];
        let edges = [edge("a", "b", "calls"), edge("b", "c", "calls")];
        let topology = Topology::from_answer(&nodes, &edges);
        for kind in LayoutKind::ALL {
            let positions = kind.compute(&topology, &Positions::new(), &FixedNodes::new());
            assert_eq!(positions.len(), 3, "{:?} dropped a node", kind);
            for point in positions.values() {
                assert!(point.x.is_finite() && point.y.is_finite());
            }
        }
    }

    #[test]
    fn grid_layout_is_deterministic() {
        let nodes = [
            node("a", "alpha", "function"),
            node("b", "beta", "function"),
        ];
        let edges = [edge("a", "b", "calls")];
        let topology = Topology::from_answer(&nodes, &edges);
        assert_eq!(
            LayoutKind::Grid.compute(&topology, &Positions::new(), &FixedNodes::new()),
            LayoutKind::Grid.compute(&topology, &Positions::new(), &FixedNodes::new())
        );
    }

    #[test]
    fn hit_test_takes_the_nearest_node_inside_the_tolerance() {
        let nodes = [
            node("a", "alpha", "function"),
            node("b", "beta", "function"),
        ];
        let edges = [edge("a", "b", "calls")];
        let topology = Topology::from_answer(&nodes, &edges);
        let mut positions = Positions::new();
        positions.insert(NodeIndex::new(0), Point2::new(0.0, 0.0));
        positions.insert(NodeIndex::new(1), Point2::new(200.0, 0.0));

        assert_eq!(
            hit_test(&topology, &positions, Point2::new(2.0, 2.0)),
            Some(0)
        );
        assert_eq!(
            hit_test(&topology, &positions, Point2::new(196.0, 0.0)),
            Some(1)
        );
        assert_eq!(
            hit_test(&topology, &positions, Point2::new(90.0, 0.0)),
            None
        );
    }

    #[test]
    fn fit_camera_brings_every_node_inside_the_viewport() {
        let mut positions = Positions::new();
        positions.insert(NodeIndex::new(0), Point2::new(-800.0, -400.0));
        positions.insert(NodeIndex::new(1), Point2::new(800.0, 400.0));

        let mut camera = compograph_render::Camera::new(Point2::ZERO, 1.0);
        let viewport = compograph_types::Vec2::new(600.0, 400.0);
        assert!(fit_camera(&mut camera, &positions, viewport, 24.0));
        for point in positions.values() {
            let screen = camera.world_to_viewport(viewport, *point);
            assert!(
                screen.x >= 0.0 && screen.x <= 600.0,
                "x {} escaped",
                screen.x
            );
            assert!(
                screen.y >= 0.0 && screen.y <= 400.0,
                "y {} escaped",
                screen.y
            );
        }
    }

    #[test]
    fn fit_camera_keeps_the_view_when_there_is_nothing_to_fit() {
        let mut camera = compograph_render::Camera::new(Point2::new(5.0, 5.0), 2.0);
        let (center, zoom) = (camera.center, camera.zoom);
        assert!(!fit_camera(
            &mut camera,
            &Positions::new(),
            compograph_types::Vec2::new(100.0, 100.0),
            8.0
        ));
        assert_eq!(camera.center, center);
        assert_eq!(camera.zoom, zoom);
    }
    #[test]
    fn capping_keeps_hubs_and_drops_edges_crossing_the_cut() {
        let nodes = [
            node("a", "alpha", "function"),
            node("b", "beta", "function"),
            node("c", "gamma", "function"),
        ];
        let edges = [
            edge("a", "b", "calls"),
            edge("a", "c", "calls"),
            edge("b", "c", "calls"),
        ];
        let topology = Topology::from_answer(&nodes, &edges);
        let (capped, dropped) = topology.capped(2);
        assert_eq!(dropped, 1);
        assert_eq!(capped.nodes().len(), 2);
        // `alpha` and `beta` have equal degree, so the stable order keeps
        // them and the edge through the dropped `gamma` disappears.
        assert_eq!(capped.edges().len(), 1);
        assert!(capped.nodes().iter().any(|node| node.label == "alpha"));
    }

    #[test]
    fn limit_clamp_keeps_the_ceiling_usable() {
        assert_eq!(clamp_limit(200), 200);
        assert_eq!(clamp_limit(0), MIN_GRAPH_NODES);
        assert_eq!(clamp_limit(10), MIN_GRAPH_NODES);
        assert_eq!(clamp_limit(50), 50);
        assert_eq!(clamp_limit(2000), 2000);
        assert_eq!(clamp_limit(9999), MAX_GRAPH_NODES);
    }

    #[test]
    fn kind_short_names_reuse_the_palette_slots() {
        assert_eq!(kind_short_name("function"), "callable");
        assert_eq!(kind_short_name("instance_method"), "callable");
        assert_eq!(kind_short_name("Trait"), "contract");
        assert_eq!(kind_short_name("struct"), "type");
        assert_eq!(kind_short_name("Class"), "type");
        assert_eq!(kind_short_name("const"), "value");
        assert_eq!(kind_short_name("module"), "container");
        assert_eq!(kind_short_name("something_new"), "node");
    }

    #[test]
    fn confidence_discount_halves_weak_evidence() {
        assert_eq!(confidence_discount("extracted"), 1.0);
        assert_eq!(confidence_discount("EXTRACTED"), 1.0);
        assert_eq!(confidence_discount("inferred"), 0.5);
        assert_eq!(confidence_discount("external"), 0.5);
        assert_eq!(confidence_discount(""), 0.5);
    }

    #[test]
    fn confidence_style_fades_with_weaker_evidence() {
        let (strong_opacity, strong_width) = confidence_style("extracted");
        let (mid_opacity, mid_width) = confidence_style("inferred");
        let (weak_opacity, weak_width) = confidence_style("external");
        assert!(strong_opacity > mid_opacity);
        assert!(mid_opacity > weak_opacity);
        assert!(strong_width >= mid_width);
        assert!(mid_width >= weak_width);
    }

    #[test]
    fn communities_separate_two_cliques() {
        let nodes = [
            node("a", "alpha", "function"),
            node("b", "beta", "function"),
            node("c", "gamma", "function"),
            node("d", "delta", "function"),
        ];
        let edges = [
            edge("a", "b", "calls"),
            edge("a", "c", "calls"),
            edge("b", "c", "calls"),
            edge("a", "d", "calls"),
        ];
        // `delta` hangs off `alpha` by one edge while the other three form
        // a triangle, so propagation keeps the triangle together.
        let topology = Topology::from_answer(&nodes, &edges);
        let assignment = topology.communities();
        assert_eq!(assignment.len(), 4);
        assert_eq!(assignment[0], assignment[1]);
        assert_eq!(assignment[0], assignment[2]);
    }

    #[test]
    fn communities_are_deterministic() {
        let nodes = [
            node("a", "alpha", "function"),
            node("b", "beta", "function"),
            node("c", "gamma", "function"),
        ];
        let edges = [edge("a", "b", "calls"), edge("b", "c", "calls")];
        let topology = Topology::from_answer(&nodes, &edges);
        assert_eq!(topology.communities(), topology.communities());
    }

    #[test]
    fn fingerprint_matches_identical_answers() {
        let nodes = [
            node("a", "alpha", "function"),
            node("b", "beta", "function"),
        ];
        let edges = [edge("a", "b", "calls")];
        let first = Topology::from_answer(&nodes, &edges);
        let second = Topology::from_answer(&nodes, &edges);
        assert_eq!(first.fingerprint(), second.fingerprint());
        let other = Topology::from_answer(&nodes, &[edge("b", "a", "calls")]);
        assert_ne!(first.fingerprint(), other.fingerprint());
    }

    #[test]
    fn community_hub_is_the_highest_degree_member() {
        let nodes = [
            node("a", "alpha", "function"),
            node("b", "beta", "function"),
            node("c", "gamma", "function"),
        ];
        let edges = [edge("a", "b", "calls"), edge("a", "c", "calls")];
        let topology = Topology::from_answer(&nodes, &edges);
        let assignment = topology.communities();
        let summary = topology.community_summary(&assignment);
        assert!(!summary.is_empty());
        let total: usize = summary.iter().map(|info| info.size).sum();
        assert_eq!(total, 3);
        // `alpha` touches both neighbours, so it hubs its community.
        let hub = summary
            .iter()
            .find(|info| info.size == 3)
            .map(|info| info.hub);
        assert_eq!(hub, Some(0));
    }

    #[test]
    fn pins_survive_force_and_hierarchy() {
        assert!(pins_survive_layout(LayoutKind::Force));
        assert!(pins_survive_layout(LayoutKind::Hierarchy));
        assert!(!pins_survive_layout(LayoutKind::Radial));
        assert!(!pins_survive_layout(LayoutKind::Grid));
    }

    #[test]
    fn minimap_hides_for_fitted_default_answers() {
        let mut positions = Positions::new();
        positions.insert(NodeIndex::new(0), Point2::new(0.0, 0.0));
        positions.insert(NodeIndex::new(1), Point2::new(100.0, 50.0));
        let mut camera = compograph_render::Camera::new(Point2::new(50.0, 25.0), 1.0);
        let viewport = compograph_types::Vec2::new(800.0, 600.0);
        fit_camera(&mut camera, &positions, viewport, 24.0);
        assert!(!minimap_visible(&positions, &camera, viewport));
        let zoomed = compograph_render::Camera::new(Point2::new(50.0, 25.0), 20.0);
        assert!(minimap_visible(&positions, &zoomed, viewport));
        assert!(!minimap_visible(&Positions::new(), &camera, viewport));
    }

    #[test]
    fn background_refine_runs_only_for_large_force_answers() {
        assert!(!should_refine_background(0, LayoutKind::Force));
        assert!(!should_refine_background(
            BACKGROUND_REFINE_THRESHOLD,
            LayoutKind::Force
        ));
        assert!(should_refine_background(
            BACKGROUND_REFINE_THRESHOLD + 1,
            LayoutKind::Force
        ));
        assert!(!should_refine_background(2000, LayoutKind::Radial));
        assert!(!should_refine_background(2000, LayoutKind::Grid));
    }

    #[test]
    fn minimap_panel_sits_in_the_bottom_right() {
        let viewport = compograph_types::Vec2::new(800.0, 600.0);
        let panel = minimap_panel_rect(viewport);
        assert_eq!(panel.size.x, MINIMAP_WIDTH);
        assert_eq!(panel.size.y, MINIMAP_HEIGHT);
        assert_eq!(
            panel.origin,
            Point2::new(
                800.0 - MINIMAP_WIDTH - MINIMAP_MARGIN,
                600.0 - MINIMAP_HEIGHT - MINIMAP_MARGIN
            )
        );
    }

    #[test]
    fn minimap_inverse_recovers_the_painted_node() {
        let mut positions = Positions::new();
        positions.insert(NodeIndex::new(0), Point2::new(0.0, 0.0));
        positions.insert(NodeIndex::new(1), Point2::new(100.0, 50.0));
        let viewport = compograph_types::Vec2::new(800.0, 600.0);
        let panel = minimap_panel_rect(viewport);
        let camera = compograph_render::Camera::new(Point2::new(50.0, 25.0), 1.0);
        let view = compograph_render::build_minimap(
            &positions,
            &camera,
            viewport,
            panel,
            MINIMAP_NODE_SIDE,
            MINIMAP_PAD,
        );
        assert_eq!(view.nodes.len(), 2);
        // The thumbnail centre maps back onto the model node within half a
        // thumbnail, so a click on the overview lands the viewport nearby.
        for thumb in &view.nodes {
            let centre = Point2::new(
                thumb.origin.x + thumb.size.x / 2.0,
                thumb.origin.y + thumb.size.y / 2.0,
            );
            let world = minimap_world_at(centre, panel, &positions, MINIMAP_NODE_SIDE, MINIMAP_PAD)
                .expect("mapped node has a world point");
            let model = positions
                .get(&thumb.id)
                .copied()
                .expect("thumbnail maps to a node");
            let tolerance = (thumb.size.x / 2.0 + 1.0).max(2.0);
            assert!(
                (world.x - model.x).abs() <= tolerance && (world.y - model.y).abs() <= tolerance,
                "world {world:?} escaped model {model:?}"
            );
        }
        assert!(
            minimap_world_at(
                Point2::new(0.0, 0.0),
                panel,
                &Positions::new(),
                MINIMAP_NODE_SIDE,
                MINIMAP_PAD
            )
            .is_none()
        );
    }

    #[test]
    fn isolated_nodes_form_only_singletons() {
        let nodes = [
            node("a", "alpha", "function"),
            node("b", "beta", "function"),
            node("c", "gamma", "function"),
        ];
        // No edges at all: propagation has nothing to join, so every
        // community is a singleton and the canvas guard hides them all.
        let topology = Topology::from_answer(&nodes, &[]);
        let assignment = topology.communities();
        assert_eq!(assignment.len(), 3);
        let summary = topology.community_summary(&assignment);
        assert_eq!(summary.len(), 3);
        assert!(summary.iter().all(|info| info.size == 1));
        assert!(summary.iter().all(|info| info.size < MIN_COMMUNITY_SIZE));
    }

    #[test]
    fn minimap_inverse_clamps_panel_rim_to_graph_bounds() {
        let mut positions = Positions::new();
        positions.insert(NodeIndex::new(0), Point2::new(0.0, 0.0));
        positions.insert(NodeIndex::new(1), Point2::new(100.0, 50.0));
        let viewport = compograph_types::Vec2::new(800.0, 600.0);
        let panel = minimap_panel_rect(viewport);
        // A press on the empty rim would otherwise map outside the graph
        // and throw the viewport onto empty space.
        let world = minimap_world_at(
            panel.origin,
            panel,
            &positions,
            MINIMAP_NODE_SIDE,
            MINIMAP_PAD,
        )
        .expect("rim point still maps somewhere");
        let graph =
            compograph_render::graph_bounds(&positions, MINIMAP_PAD).expect("graph has bounds");
        assert!(world.x >= graph.origin.x && world.x <= graph.origin.x + graph.size.x);
        assert!(world.y >= graph.origin.y && world.y <= graph.origin.y + graph.size.y);
    }

    /// Manual probe for the synchronous tier budget, not a regression test.
    ///
    /// Wall time depends on machine and profile, so this only prints;
    /// run explicitly on the reference machine and record the numbers.
    #[test]
    #[ignore]
    fn sync_tier_wall_times() {
        for count in [300usize, 800, 2000] {
            let nodes: Vec<GraphNode> = (0..count)
                .map(|i| node(&format!("n{i}"), &format!("label{i}"), "function"))
                .collect();
            let edges: Vec<GraphEdge> = (0..count.saturating_sub(1))
                .map(|i| edge(&format!("n{i}"), &format!("n{}", i + 1), "calls"))
                .collect();
            let topology = Topology::from_answer(&nodes, &edges);
            let start = std::time::Instant::now();
            let positions =
                LayoutKind::Force.compute(&topology, &Positions::new(), &FixedNodes::new());
            eprintln!(
                "sync force: {count} nodes -> {} positions in {:?}",
                positions.len(),
                start.elapsed()
            );
        }
    }

    #[test]
    fn hierarchy_positions_every_node_and_stays_deterministic() {
        let nodes = [
            node("a", "alpha", "function"),
            node("b", "beta", "function"),
            node("c", "gamma", "function"),
        ];
        let edges = [edge("a", "b", "calls"), edge("b", "c", "calls")];
        let topology = Topology::from_answer(&nodes, &edges);
        let first = LayoutKind::Hierarchy.compute(&topology, &Positions::new(), &FixedNodes::new());
        let second =
            LayoutKind::Hierarchy.compute(&topology, &Positions::new(), &FixedNodes::new());
        assert_eq!(first.len(), 3);
        assert_eq!(first, second);
        assert!(pins_survive_layout(LayoutKind::Hierarchy));
        assert!(!pins_survive_layout(LayoutKind::Radial));
        assert!(!pins_survive_layout(LayoutKind::Grid));
    }

    #[test]
    fn domain_mapping_trusts_the_backend_field_first() {
        assert_eq!(edge_domain("call", "whatever"), "call");
        assert_eq!(edge_domain("", "call.direct"), "call");
        assert_eq!(edge_domain("", "dependency.import.named"), "dependency");
        assert_eq!(edge_domain("", "contains"), "structural");
        assert_eq!(edge_domain("", "type_reference"), "reference");
        assert_eq!(edge_domain("", "callback.event"), "template");
        assert_eq!(edge_domain("", "mystery"), "other");
        assert_eq!(domain_tint("call", ""), 0x2563eb);
        assert_eq!(domain_tint("", "dependency.import"), 0x737373);
        assert_eq!(domain_dash("dependency", ""), Some((6.0, 4.0)));
        assert_eq!(domain_dash("reference", ""), Some((2.0, 3.0)));
        assert_eq!(domain_dash("call", ""), None);
    }

    #[test]
    fn weight_width_clamps_to_the_shared_span() {
        assert!((weight_width(0.3) - 1.0).abs() < 1e-3);
        assert!((weight_width(4.0) - 4.5).abs() < 1e-3);
        assert!((weight_width(0.0) - 1.0).abs() < 1e-3);
        assert!((weight_width(99.0) - 4.5).abs() < 1e-3);
        assert!((weight_width(f32::NAN) - 1.0).abs() < 1e-3);
        let mid = weight_width(1.0);
        assert!(mid > 1.0 && mid < 4.5);
    }

    #[test]
    fn edge_attenuation_combines_conditional_and_external() {
        assert!((edge_attenuation("extracted", false, false) - 1.0).abs() < 1e-6);
        assert!((edge_attenuation("extracted", false, true) - 0.45).abs() < 1e-6);
        assert!((edge_attenuation("extracted", true, false) - 0.6).abs() < 1e-6);
        assert!((edge_attenuation("external", true, false) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn node_shapes_follow_the_shared_vocabulary() {
        use compograph_render::NodeShape as Shape;
        assert_eq!(node_shape("function"), Shape::RoundedRect);
        assert_eq!(node_shape("struct"), Shape::Square);
        assert_eq!(node_shape("trait"), Shape::Hexagon);
        assert_eq!(node_shape("variable"), Shape::Ellipse);
        assert_eq!(node_shape("module"), Shape::Octagon);
        assert_eq!(node_shape("external"), Shape::Diamond);
        assert_eq!(node_shape("something_new"), Shape::Pentagon);
    }

    #[test]
    fn search_and_domain_filters_behave() {
        assert!(matches_search("AlphaBeta", ""));
        assert!(matches_search("AlphaBeta", "a"));
        assert!(matches_search("AlphaBeta", "alpha"));
        assert!(matches_search("AlphaBeta", "ALPHA"));
        assert!(!matches_search("AlphaBeta", "zeta"));
        let visible = vec!["call".to_string(), "reference".to_string()];
        assert!(domain_visible("call", "", &visible));
        assert!(!domain_visible("dependency", "", &visible));
        assert!(domain_visible("", "call.direct", &visible));
        assert!(in_highlight_set("sym:1", "alpha", &["alpha".to_string()]));
        assert!(!in_highlight_set("sym:1", "alpha", &["beta".to_string()]));
    }
}
