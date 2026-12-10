//! Interactive relation canvas for the graph panel.
//!
//! The widget owns one answer's topology plus its viewport. Painting is
//! delegated to the `compograph` paint plans, which take fully resolved screen
//! geometry: this module only decides positions, colours and what the pointer
//! did. Layout runs once per answer, not per frame.

use std::collections::HashMap;

use compograph_graph::{AdjacencySnapshot, FixedNodes, NodeIndex, Positions};
use compograph_host_gpui::graph_view;
use compograph_interact::{PanState, drag_position, wheel_zoom_factor};
use compograph_layout::{ForceOptions, ForceSimulation};
use compograph_render::WaypointStore;
use compograph_render::{
    COMPOUND_PADDING, Camera, DetailLevel, EDGE_AGGREGATION_THRESHOLD, EdgeDash, EdgePaintOptions,
    EdgeStyle, ExportRequest, ExportScope, ExportSnapshot, GraphTokens, HIGHLIGHT_EDGE_TINT,
    HOVER_NODE_FILL, ImageCache, LabelStyle, LodParams, NodeContent, NodeFill, NodeShape, NodeStyle,
    PaintedContainer, SELECTED_NODE_FILL, build_minimap, encode_png, export_pixels,
    paint_arrows_for_level, paint_edge_labels_for, paint_edges_for, paint_labels_for,
    paint_nodes_for_level, scc_fill, world_viewport_rect,
};
use compograph_types::{Point2, Rect, Vec2};
use gpui_kit::{
    Bounds, Context, CursorStyle, EventEmitter, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Render, ScrollDelta,
    ScrollEvent, Styled as _, Task, Window, div,
};

use crate::design_tokens::{self, Section};
use crate::graph::model::{self, CanvasNode, LayoutKind, NODE_HALF_EXTENT, Topology};

/// Margin kept clear around a fitted graph, in logical pixels.
const FIT_PADDING: f32 = 28.0;

/// Pixels per scroll line, used when the platform reports pixel deltas.
const SCROLL_PIXELS_PER_LINE: f32 = 40.0;

/// Requests the canvas sends to its host panel.
///
/// The canvas never talks to the client or the navigator: it reports what the
/// user asked for and the panel decides, so the widget stays reusable and
/// testable without a backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CanvasEvent {
    /// A node was double clicked: re-root the neighbourhood on it.
    Expand { label: String },
}

/// Painted topology plus its camera and pointer state.
pub struct GraphCanvas {
    topology: Topology,
    layout_kind: LayoutKind,
    positions: Positions,
    camera: Camera,
    bounds: Option<Bounds<Pixels>>,
    viewport: Vec2,
    pan: PanState,
    hovered: Option<usize>,
    selected: Option<usize>,
    fit_pending: bool,
    /// Relation text per endpoint pair, indexed once per answer instead of on
    /// every frame.
    relations: HashMap<(usize, usize), String>,
    /// Confidence text per endpoint pair, mirroring `relations` for styling.
    edge_confidence: HashMap<(usize, usize), String>,
    /// Node degree per canvas index, driving the node size.
    degrees: Vec<usize>,
    /// Dragged nodes, pinned while the surrounding layout settles.
    fixed: FixedNodes,
    /// In-progress node drag: node index plus the grab offset in model units.
    drag: Option<(usize, Vec2)>,
    /// Monotonic run id; stale background chunks drop instead of painting.
    generation: u64,
    /// In-flight background refinement, held so replacing it cancels the run.
    refine_task: Option<Task<()>>,
    /// True while the pointer steers the minimap overview instead of the canvas.
    minimap_drag: bool,
    /// Cached community id per node plus the answer hash it was computed for.
    communities: Vec<usize>,
    communities_fingerprint: u64,
    /// Per community id, true when the community is big enough to dye.
    ///
    /// Singleton communities carry no grouping information; dyeing each a
    /// saturated fill turns the canvas into confetti, so they fall back to
    /// the type palette while real communities keep their colour.
    significant: Vec<bool>,
    /// Whether community colours and container boxes are drawn.
    cluster_enabled: bool,
    /// Relation domains kept visible; hidden-domain edges are not drawn.
    visible_domains: Vec<String>,
    /// Case-insensitive substring highlighting matching nodes.
    search: String,
    /// Whether every edge carries its relation label.
    show_edge_labels: bool,
    /// Node ids or labels flagged as direct impact of a changed scope.
    impact_direct: Vec<String>,
    /// Node ids or labels flagged as transitive impact.
    impact_indirect: Vec<String>,
    /// Nodes removed by the panel's ceiling on the last answer.
    dropped: usize,
    /// Current paint detail, selected per frame from zoom and visible count.
    level: DetailLevel,
    /// Thresholds mapping zoom and visible count to a paint detail.
    lod: LodParams,
    /// Decoded node-image pixels keyed by path. The code graph carries no
    /// image nodes today, so this stays empty and every node keeps its solid
    /// fill; the field exists so the render/export calls satisfy the kernel
    /// contract without allocating a cache per frame.
    images: ImageCache,
}

impl EventEmitter<CanvasEvent> for GraphCanvas {}

impl GraphCanvas {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let _ = cx;
        Self {
            topology: Topology::default(),
            layout_kind: LayoutKind::default(),
            positions: Positions::new(),
            camera: Camera::new(Point2::ZERO, 1.0),
            bounds: None,
            viewport: Vec2::ZERO,
            pan: PanState::default(),
            hovered: None,
            selected: None,
            fit_pending: true,
            relations: HashMap::new(),
            edge_confidence: HashMap::new(),
            degrees: Vec::new(),
            fixed: FixedNodes::new(),
            drag: None,
            generation: 0,
            refine_task: None,
            minimap_drag: false,
            communities: Vec::new(),
            communities_fingerprint: 0,
            significant: Vec::new(),
            cluster_enabled: true,
            visible_domains: model::DOMAIN_ORDER
                .iter()
                .map(|domain| domain.to_string())
                .collect(),
            search: String::new(),
            show_edge_labels: false,
            impact_direct: Vec::new(),
            impact_indirect: Vec::new(),
            dropped: 0,
            level: DetailLevel::Full,
            lod: LodParams::default(),
            images: ImageCache::new(),
        }
    }

    /// Replaces the drawn answer and re-runs the layout.
    ///
    /// The camera refits because a new answer is a different graph: keeping
    /// the previous viewport would land the user on empty space. Dragged
    /// pins belong to the old topology, so they are cleared with it.
    pub fn set_topology(&mut self, topology: Topology, dropped: usize, cx: &mut Context<Self>) {
        self.topology = topology;
        self.dropped = dropped;
        self.relations = self
            .topology
            .edges()
            .iter()
            .map(|edge| ((edge.source, edge.target), edge.relation.clone()))
            .collect();
        self.edge_confidence = self
            .topology
            .edges()
            .iter()
            .map(|edge| ((edge.source, edge.target), edge.confidence.clone()))
            .collect();
        self.selected = None;
        self.hovered = None;
        self.fixed.clear();
        self.drag = None;
        self.minimap_drag = false;
        self.cancel_refinement();
        self.degrees = self.topology.degrees();
        self.positions =
            self.layout_kind
                .compute(&self.topology, &Positions::new(), &FixedNodes::new());
        self.refresh_communities();
        self.fit_pending = true;
        self.fit();
        self.maybe_refine_background(cx);
        cx.notify();
    }

    pub fn layout_kind(&self) -> LayoutKind {
        self.layout_kind
    }

    /// Switches the layout family and refits the camera.
    ///
    /// The current arrangement seeds the next run and dragged pins travel
    /// with it; radial and grid placements are deterministic, so switching
    /// there clears the pins instead of bending the geometry.
    pub fn set_layout(&mut self, kind: LayoutKind, cx: &mut Context<Self>) {
        if self.layout_kind == kind {
            return;
        }
        self.layout_kind = kind;
        if !model::pins_survive_layout(kind) {
            self.fixed.clear();
        }
        self.drag = None;
        self.minimap_drag = false;
        self.cancel_refinement();
        let previous = self.positions.clone();
        self.positions = kind.compute(&self.topology, &previous, &self.fixed);
        self.fit_pending = true;
        self.fit();
        self.maybe_refine_background(cx);
        cx.notify();
    }

    /// Drops any in-flight background refinement without touching positions.
    ///
    /// Drags, answer swaps and layout switches all cancel first: a late
    /// chunk must never overwrite the arrangement the user already sees.
    fn cancel_refinement(&mut self) {
        self.generation += 1;
        self.refine_task = None;
    }

    /// Panel rectangle of the minimap overview in canvas-local pixels.
    fn minimap_rect(&self) -> Rect {
        model::minimap_panel_rect(self.viewport)
    }

    /// Moves the viewport centre to the model point under a minimap point.
    fn focus_minimap_at(&mut self, point: Point2) {
        let panel = self.minimap_rect();
        if let Some(world) = model::minimap_world_at(
            point,
            panel,
            &self.positions,
            model::MINIMAP_NODE_SIDE,
            model::MINIMAP_PAD,
        ) {
            self.camera.center = world;
        }
    }

    /// Refines a large force answer in the background after the fast first frame.
    ///
    /// The synchronous layout already painted, so refinement only converges
    /// the same arrangement through chunked write-backs. The generation
    /// guard drops stale chunks after a newer answer, layout or drag.
    fn maybe_refine_background(&mut self, cx: &mut Context<Self>) {
        if !model::should_refine_background(self.topology.nodes().len(), self.layout_kind) {
            return;
        }
        if self.positions.is_empty() {
            return;
        }
        self.generation += 1;
        let generation = self.generation;
        let snapshot = AdjacencySnapshot::from_parts(self.topology.ids(), self.topology.pairs());
        let working = self.positions.clone();
        let fixed = self.fixed.clone();
        let options = ForceOptions {
            initial_temp: model::BACKGROUND_INITIAL_TEMP,
            ..ForceOptions::default()
        };
        let task = cx.spawn(async move |weak, cx| {
            let mut simulation = ForceSimulation::new(options);
            let mut working = working;
            let mut snapshot = snapshot;
            for _ in 0..model::BACKGROUND_MAX_CHUNKS {
                let fixed_chunk = fixed.clone();
                let outcome = cx
                    .background_executor()
                    .spawn(async move {
                        simulation.advance(
                            &snapshot,
                            &mut working,
                            &fixed_chunk,
                            model::BACKGROUND_CHUNK_ITERATIONS,
                        );
                        let settled = simulation.is_settled();
                        (simulation, working, snapshot, settled)
                    })
                    .await;
                let (simulation_back, working_back, snapshot_back, settled) = outcome;
                simulation = simulation_back;
                working = working_back;
                snapshot = snapshot_back;
                let settled_now = settled;
                let stale = weak
                    .update(&mut *cx, |this: &mut Self, cx| {
                        if this.generation != generation {
                            return true;
                        }
                        this.positions = working.clone();
                        cx.notify();
                        false
                    })
                    .unwrap_or(true);
                if stale || settled_now {
                    weak.update(&mut *cx, |this: &mut Self, _| {
                        if this.generation == generation {
                            this.refine_task = None;
                        }
                    })
                    .ok();
                    break;
                }
            }
        });
        self.refine_task = Some(task);
    }

    /// Nodes removed from the current answer by the ceiling.
    pub fn dropped_nodes(&self) -> usize {
        self.dropped
    }

    /// Dragged pins currently held.
    pub fn pinned_count(&self) -> usize {
        self.fixed.len()
    }

    /// Toggles the community colouring and container layer.
    ///
    /// The switch never re-runs the layout: clustering is a dye over the
    /// current arrangement, orthogonal to every layout family.
    pub fn set_cluster_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.cluster_enabled == enabled {
            return;
        }
        self.cluster_enabled = enabled;
        cx.notify();
    }

    /// Visible relation domains, in display order.
    pub fn visible_domains(&self) -> &[String] {
        &self.visible_domains
    }

    /// Replaces the visible domain set; hidden-domain edges stay in memory.
    pub fn set_visible_domains(&mut self, domains: Vec<String>, cx: &mut Context<Self>) {
        self.visible_domains = domains;
        cx.notify();
    }

    /// Whether every edge carries its relation label.
    pub fn show_edge_labels(&self) -> bool {
        self.show_edge_labels
    }

    /// Toggles relation labels on every edge.
    pub fn set_show_edge_labels(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.show_edge_labels == enabled {
            return;
        }
        self.show_edge_labels = enabled;
        cx.notify();
    }

    /// Replaces the canvas search needle; short needles disable filtering.
    pub fn set_search(&mut self, needle: String, cx: &mut Context<Self>) {
        if self.search == needle {
            return;
        }
        self.search = needle;
        cx.notify();
    }

    /// Replaces the impact highlight sets matched by node id or label.
    pub fn set_impact(
        &mut self,
        direct: Vec<String>,
        indirect: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        self.impact_direct = direct;
        self.impact_indirect = indirect;
        cx.notify();
    }

    /// Clears both impact highlight sets.
    /// True when the node belongs to the direct impact set.
    fn is_direct(&self, index: usize) -> bool {
        let Some(node) = self.topology.nodes().get(index) else {
            return false;
        };
        model::in_highlight_set(&node.id, &node.label, &self.impact_direct)
    }

    /// True when the node belongs to the transitive impact set.
    fn is_indirect(&self, index: usize) -> bool {
        let Some(node) = self.topology.nodes().get(index) else {
            return false;
        };
        model::in_highlight_set(&node.id, &node.label, &self.impact_indirect)
    }

    /// True when the pair survives the domain filter.
    fn pair_visible(&self, source: usize, target: usize) -> bool {
        let Some(edge) = self.topology.edge_between(source, target) else {
            return true;
        };
        model::domain_visible(&edge.domain, &edge.relation, &self.visible_domains)
    }

    /// Recomputes the cached partition when the answer changed.
    fn refresh_communities(&mut self) {
        let fingerprint = self.topology.fingerprint();
        if fingerprint != self.communities_fingerprint {
            self.communities = self.topology.communities();
            self.communities_fingerprint = fingerprint;
            let summary = self.topology.community_summary(&self.communities);
            let mut significant = vec![false; summary.len()];
            for info in &summary {
                if info.size >= model::MIN_COMMUNITY_SIZE {
                    significant[info.id] = true;
                }
            }
            self.significant = significant;
        }
    }

    /// Community entries with hub labels and fills, largest first.
    ///
    /// Only non-trivial communities are listed: singleton entries would
    /// explode the legend while explaining nothing. The panel legend reads
    /// this; fewer than two listed communities yield no rows.
    pub fn community_legend(&self) -> Vec<(String, usize, u32)> {
        if !self.cluster_enabled || self.communities.len() != self.topology.nodes().len() {
            return Vec::new();
        }
        let mut summary = self.topology.community_summary(&self.communities);
        summary.retain(|info| info.size >= model::MIN_COMMUNITY_SIZE);
        if summary.len() < 2 {
            return Vec::new();
        }
        summary.sort_by(|left, right| {
            right
                .size
                .cmp(&left.size)
                .then_with(|| left.hub.cmp(&right.hub))
        });
        summary
            .into_iter()
            .map(|info| {
                let label = self.topology.nodes()[info.hub].label.clone();
                (label, info.size, scc_fill(info.id))
            })
            .collect()
    }

    /// One screen-space container per community, titled by its hub.
    ///
    /// Bounds derive from the live member positions with the compound
    /// padding, then project through the camera; trivial communities draw
    /// no box since a frame around one node explains nothing.
    fn containers(&self) -> Vec<PaintedContainer> {
        if !self.cluster_enabled || self.communities.len() != self.topology.nodes().len() {
            return Vec::new();
        }
        let summary = self.topology.community_summary(&self.communities);
        if summary
            .iter()
            .filter(|info| info.size >= model::MIN_COMMUNITY_SIZE)
            .count()
            < 2
        {
            return Vec::new();
        }
        let pad = model::NODE_HALF_EXTENT + COMPOUND_PADDING;
        let mut boxes = Vec::with_capacity(summary.len());
        for info in summary
            .iter()
            .filter(|info| info.size >= model::MIN_COMMUNITY_SIZE)
        {
            let mut min_x = f32::INFINITY;
            let mut min_y = f32::INFINITY;
            let mut max_x = f32::NEG_INFINITY;
            let mut max_y = f32::NEG_INFINITY;
            let mut placed = false;
            for (node, community) in self.communities.iter().enumerate() {
                if *community != info.id {
                    continue;
                }
                if let Some(point) = self.positions.get(&NodeIndex::new(node)) {
                    min_x = min_x.min(point.x);
                    min_y = min_y.min(point.y);
                    max_x = max_x.max(point.x);
                    max_y = max_y.max(point.y);
                    placed = true;
                }
            }
            if !placed {
                continue;
            }
            let near = self
                .camera
                .world_to_viewport(self.viewport, Point2::new(min_x - pad, min_y - pad));
            let far = self
                .camera
                .world_to_viewport(self.viewport, Point2::new(max_x + pad, max_y + pad));
            boxes.push(PaintedContainer {
                id: NodeIndex::new(info.hub),
                rect: Rect::from_corners(near, far),
                title: self.topology.nodes()[info.hub].label.clone(),
            });
        }
        boxes
    }

    /// Rasterise the graph to a PNG in the requested scope.
    ///
    /// The export snapshot is plain data so the software rasteriser can run
    /// on the interface thread without touching the entity or the window.
    pub fn export_png(&self, scope: ExportScope) -> Option<Vec<u8>> {
        if self.topology.nodes().is_empty() {
            return None;
        }
        let node_ids: Vec<NodeIndex> = (0..self.topology.nodes().len())
            .map(NodeIndex::new)
            .collect();
        let pairs: Vec<(NodeIndex, NodeIndex)> = self
            .topology
            .pairs()
            .into_iter()
            .filter(|(source, target)| self.pair_visible(source.index(), target.index()))
            .collect();
        let node_styles = node_ids
            .iter()
            .map(|node| (*node, self.node_style(*node)))
            .collect();
        let edge_styles = pairs
            .iter()
            .map(|(source, target)| ((*source, *target), self.edge_style(*source, *target)))
            .collect();
        let node_texts = node_ids
            .iter()
            .filter_map(|node| self.node_label(*node).map(|text| (*node, text)))
            .collect();
        let edge_texts = pairs
            .iter()
            .filter_map(|(source, target)| {
                self.edge_label(*source, *target)
                    .map(|text| ((*source, *target), text))
            })
            .collect();
        let viewport = if self.viewport.x > 0.0 && self.viewport.y > 0.0 {
            self.viewport
        } else {
            Vec2::new(800.0, 600.0)
        };
        let snapshot = ExportSnapshot {
            node_ids,
            pairs,
            positions: self.positions.clone(),
            node_styles,
            edge_styles,
            node_texts,
            edge_texts,
            camera: self.camera,
            viewport,
            aggregate: false,
            waypoints: WaypointStore::new(),
            images: self.images.clone(),
        };
        let request = ExportRequest {
            scope,
            scale: 2.0,
            viewport,
        };
        let (pixels, width, height) = export_pixels(scope, request, &snapshot)?;
        Some(encode_png(width, height, &pixels))
    }

    pub fn selected_node(&self) -> Option<&CanvasNode> {
        self.selected
            .and_then(|index| self.topology.nodes().get(index))
    }

    /// Neighbours of the selected node, split by direction.
    pub fn selected_neighbours(&self) -> (Vec<&CanvasNode>, Vec<&CanvasNode>) {
        let Some(selected) = self.selected else {
            return (Vec::new(), Vec::new());
        };
        let mut outgoing = Vec::new();
        let mut incoming = Vec::new();
        for edge in self.topology.edges() {
            if edge.source == selected
                && let Some(node) = self.topology.nodes().get(edge.target)
            {
                outgoing.push(node);
            }
            if edge.target == selected
                && let Some(node) = self.topology.nodes().get(edge.source)
            {
                incoming.push(node);
            }
        }
        (outgoing, incoming)
    }

    /// Frames the whole topology in the viewport.
    pub fn fit(&mut self) -> bool {
        if self.viewport.x <= 1.0 || self.viewport.y <= 1.0 {
            self.fit_pending = true;
            return false;
        }
        let fitted = model::fit_camera(
            &mut self.camera,
            &self.positions,
            self.viewport,
            FIT_PADDING,
        );
        self.fit_pending = !fitted;
        fitted
    }

    pub fn zoom_in(&mut self, cx: &mut Context<Self>) {
        self.zoom(1.25, cx);
    }

    pub fn zoom_out(&mut self, cx: &mut Context<Self>) {
        self.zoom(0.8, cx);
    }

    /// Moves the viewport centre onto the node with the given id or label.
    pub fn center_on_label(&mut self, needle: &str, cx: &mut Context<Self>) -> bool {
        let position = self
            .topology
            .nodes()
            .iter()
            .position(|node| node.id == needle || node.label == needle)
            .and_then(|index| self.positions.get(&NodeIndex::new(index)).copied());
        let Some(point) = position else {
            return false;
        };
        self.camera.center = point;
        cx.notify();
        true
    }

    /// Frames all nodes matching the current search string.
    ///
    /// Short needles and empty matches keep the viewport untouched so
    /// typing never throws the picture onto empty space.
    pub fn focus_matches(&mut self, cx: &mut Context<Self>) -> bool {
        if self.search.trim().len() < 2 {
            return false;
        }
        let mut subset = Positions::new();
        for (index, node) in self.topology.nodes().iter().enumerate() {
            if model::matches_search(&node.label, &self.search)
                && let Some(point) = self.positions.get(&NodeIndex::new(index)).copied()
            {
                subset.insert(NodeIndex::new(index), point);
            }
        }
        if subset.is_empty() || self.viewport.x <= 1.0 || self.viewport.y <= 1.0 {
            return false;
        }
        let fitted = model::fit_camera(&mut self.camera, &subset, self.viewport, FIT_PADDING);
        if fitted {
            cx.notify();
        }
        fitted
    }

    fn zoom(&mut self, factor: f32, cx: &mut Context<Self>) {
        let anchor = Point2::new(self.viewport.x / 2.0, self.viewport.y / 2.0);
        self.camera.zoom_at(self.viewport, anchor, factor);
        cx.notify();
    }

    /// Pointer position in canvas-local logical pixels.
    fn local(&self, position: gpui_kit::Point<Pixels>) -> Option<Point2> {
        let bounds = self.bounds?;
        Some(Point2::new(
            f32::from(position.x - bounds.origin.x),
            f32::from(position.y - bounds.origin.y),
        ))
    }

    fn measure(&mut self, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        let size = Vec2::new(f32::from(bounds.size.width), f32::from(bounds.size.height));
        let moved = self
            .bounds
            .is_none_or(|known| known.origin != bounds.origin || known.size != bounds.size);
        if !moved {
            return;
        }
        let resized = self.viewport != size;
        self.bounds = Some(bounds);
        self.viewport = size;
        // A resized viewport keeps the fitted framing instead of leaving the
        // graph outside the new bounds. A pure move (the panel scrolled) only
        // updates the origin used for pointer mapping; notifying there would
        // repaint on every scroll frame.
        if self.fit_pending || resized {
            self.fit();
            cx.notify();
        }
    }

    /// Fill and border of one node: community colour over the kind palette.
    ///
    /// Clustering dyes the fill through the kernel group palette while the
    /// border keeps the kind palette, so both channels stay readable side
    /// by side. Singleton members keep the type fill: their community dye
    /// would be confetti, not information.
    fn node_colors(&self, index: usize) -> (u32, u32) {
        let Some(node) = self.topology.nodes().get(index) else {
            return (DEFAULT_FILL, DEFAULT_STROKE);
        };
        let (_, stroke) = palette(&node.kind);
        let fill = if self.cluster_enabled
            && let Some(community) = self.communities.get(index)
            && self.significant.get(*community).copied().unwrap_or(false)
        {
            scc_fill(*community)
        } else {
            palette(&node.kind).0
        };
        (fill, stroke)
    }

    fn node_style(&self, node: NodeIndex) -> NodeStyle {
        let index = node.index();
        let (fill, kind_stroke) = self.node_colors(index);
        let selected = self.selected == Some(index);
        let hovered = self.hovered == Some(index);
        let direct = !selected && self.is_direct(index);
        let indirect = !selected && !direct && self.is_indirect(index);
        let searching = self.search.trim().len() >= 2;
        let matched = !searching
            || self
                .topology
                .nodes()
                .get(index)
                .is_some_and(|node| model::matches_search(&node.label, &self.search));
        NodeStyle {
            fill: NodeFill::solid(if selected {
                SELECTED_NODE_FILL
            } else if hovered {
                HOVER_NODE_FILL
            } else {
                fill
            }),
            stroke: if direct || indirect {
                IMPACT_STROKE
            } else {
                kind_stroke
            },
            stroke_width: if selected {
                2.5
            } else if direct {
                3.0
            } else if indirect {
                2.0
            } else {
                1.5
            },
            opacity: if matched { 1.0 } else { 0.25 },
            label_size: if selected { 13.0 } else { 12.0 },
            // Hubs grow slightly with degree so fan-in is visible before any
            // node is selected.
            scale: if selected {
                1.45
            } else if hovered {
                1.25
            } else {
                1.0 + (self.degrees.get(index).copied().unwrap_or(0).min(8) as f32) * 0.04
            },
            shape: self
                .topology
                .nodes()
                .get(index)
                .map(|node| model::node_shape(&node.kind))
                .unwrap_or(NodeShape::Circle),
            image: None,
            label: LabelStyle::default(),
        }
    }

    /// True when the pair touches the selection.
    fn highlighted(&self, source: NodeIndex, target: NodeIndex) -> bool {
        self.selected
            .is_some_and(|selected| selected == source.index() || selected == target.index())
    }

    fn edge_style(&self, source: NodeIndex, target: NodeIndex) -> EdgeStyle {
        let highlighted = self.highlighted(source, target);
        let stored = self.topology.edge_between(source.index(), target.index());
        let confidence = stored
            .map(|edge| edge.confidence.as_str())
            .or_else(|| {
                self.edge_confidence
                    .get(&(source.index(), target.index()))
                    .map(String::as_str)
            })
            .unwrap_or("extracted");
        let domain = stored.map(|edge| edge.domain.as_str()).unwrap_or("");
        let relation = stored.map(|edge| edge.relation.as_str()).unwrap_or("");
        let weight = stored.map(|edge| edge.weight).unwrap_or(1.0);
        let has_cfg = stored
            .and_then(|edge| edge.cfg_condition.as_ref())
            .is_some_and(|guard| !guard.trim().is_empty());
        let external = stored.is_some_and(|edge| edge.is_external);
        let (confidence_opacity, _) = model::confidence_style(confidence);
        let dimmed = self.selected.is_some() && !highlighted;
        let base_opacity = if dimmed { 0.25 } else { 0.9 };
        let searching = self.search.trim().len() >= 2;
        let search_dimmed = searching
            && [source.index(), target.index()].iter().all(|index| {
                self.topology
                    .nodes()
                    .get(*index)
                    .is_none_or(|node| !model::matches_search(&node.label, &self.search))
            });
        let opacity = if search_dimmed {
            0.12
        } else {
            base_opacity
                * confidence_opacity
                * model::edge_attenuation(confidence, external, has_cfg)
        };
        let dash = if confidence.eq_ignore_ascii_case("extracted") {
            model::domain_dash(domain, relation).map(|(on, off)| EdgeDash::new(on, off))
        } else if confidence.eq_ignore_ascii_case("inferred") {
            Some(EdgeDash::new(6.0, 4.0))
        } else {
            Some(EdgeDash::new(2.0, 3.0))
        };
        EdgeStyle {
            tint: if highlighted {
                HIGHLIGHT_EDGE_TINT
            } else {
                model::domain_tint(domain, relation)
            },
            width: if highlighted {
                2.0
            } else {
                model::weight_width(weight)
            },
            opacity,
            dash,
            arrow: model::domain_arrow(domain, relation),
            arrow_scale: if highlighted { 1.2 } else { 1.0 },
            ..EdgeStyle::default()
        }
    }

    fn node_label(&self, node: NodeIndex) -> Option<String> {
        self.topology
            .nodes()
            .get(node.index())
            .map(|node| node.label.clone())
    }

    /// Short type name drawn under the node label.
    fn node_content(&self, node: NodeIndex) -> Option<NodeContent> {
        let kind = &self.topology.nodes().get(node.index())?.kind;
        Some(NodeContent {
            icon: None,
            subtitle: Some(model::kind_short_name(kind).to_string()),
            badge: None,
            badge_tone: None,
        })
    }

    fn edge_label(&self, source: NodeIndex, target: NodeIndex) -> Option<String> {
        if !self.show_edge_labels && !self.highlighted(source, target) {
            return None;
        }
        self.relations
            .get(&(source.index(), target.index()))
            .cloned()
    }

    /// Node indices whose body overlaps the viewport.
    fn visible(&self) -> Vec<NodeIndex> {
        let rect = world_viewport_rect(&self.camera, self.viewport);
        let mut visible = Vec::new();
        for index in 0..self.topology.nodes().len() {
            let node = NodeIndex::new(index);
            let Some(point) = self.positions.get(&node) else {
                continue;
            };
            // The body is half an extent wide, so a node whose centre sits just
            // outside the rect still paints inside it.
            let near = point.x + NODE_HALF_EXTENT >= rect.origin.x
                && point.x - NODE_HALF_EXTENT <= rect.origin.x + rect.size.x
                && point.y + NODE_HALF_EXTENT >= rect.origin.y
                && point.y - NODE_HALF_EXTENT <= rect.origin.y + rect.size.y;
            if near {
                visible.push(node);
            }
        }
        visible
    }
}

impl Render for GraphCanvas {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = self.viewport;
        let visible = self.visible();
        let pairs: Vec<(NodeIndex, NodeIndex)> = self
            .topology
            .pairs()
            .into_iter()
            .filter(|(source, target)| {
                self.positions.contains_key(source)
                    && self.positions.contains_key(target)
                    && self.pair_visible(source.index(), target.index())
            })
            .collect();
        let camera = self.camera;
        let positions = &self.positions;
        let level = self.lod.select(camera.zoom, visible.len(), self.level);
        self.level = level;

        let nodes = paint_nodes_for_level(&visible, positions, &camera, viewport, level, |node| {
            self.node_style(node)
        });
        let options = EdgePaintOptions {
            level,
            aggregate_threshold: EDGE_AGGREGATION_THRESHOLD,
            force_haystack: false,
            ortho: None,
            taxi: None,
        };
        let edges = paint_edges_for(
            &pairs,
            positions,
            &camera,
            viewport,
            options,
            |source, target| self.edge_style(source, target),
        );
        let arrows = paint_arrows_for_level(&edges, level);
        let labels = paint_labels_for(&nodes, level, |node| self.node_label(node), |_| 12.0);
        let edge_labels = paint_edge_labels_for(
            &edges,
            level,
            |source, target| self.edge_label(source, target),
            |_, _| 11.0,
        );
        let cursor = if self.hovered.is_some() || self.pan.is_active() || self.drag.is_some() {
            CursorStyle::PointingHand
        } else {
            CursorStyle::Arrow
        };
        let containers = self.containers();
        let minimap = if model::minimap_visible(&self.positions, &self.camera, viewport) {
            let rect = self.minimap_rect();
            Some(build_minimap(
                &self.positions,
                &self.camera,
                viewport,
                rect,
                model::MINIMAP_NODE_SIDE,
                model::MINIMAP_PAD,
            ))
        } else {
            None
        };
        // The canvas area is only known once the element has been laid out, so
        // the measurement lands here and the next frame draws with it.
        let weak = cx.entity().downgrade();

        div()
            .relative()
            .size_full()
            .cursor(cursor)
            .child(graph_view(
                containers,
                nodes,
                edges,
                arrows,
                labels,
                edge_labels,
                None,
                &self.images,
                &GraphTokens::light(),
                |node| self.node_content(node),
                minimap,
            ))
            .on_children_prepainted(move |bounds: Vec<Bounds<Pixels>>, _window, cx| {
                if let Some(bounds) = bounds.first().copied() {
                    let _ = weak.update(cx, |this, cx| this.measure(bounds, cx));
                }
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                    let Some(local) = this.local(event.position) else {
                        return;
                    };
                    // The overview steers the viewport: a press inside it
                    // recentres there instead of starting a node drag or pan.
                    if model::minimap_visible(&this.positions, &this.camera, this.viewport)
                        && this.minimap_rect().contains(local)
                    {
                        this.focus_minimap_at(local);
                        this.minimap_drag = true;
                        cx.notify();
                        return;
                    }
                    let world = this.camera.viewport_to_world(this.viewport, local);
                    match model::hit_test(&this.topology, &this.positions, world) {
                        Some(index) => {
                            // A second click on the same node re-roots the
                            // neighbourhood, matching the web canvas.
                            if event.click_count >= 2
                                && let Some(node) = this.topology.nodes().get(index)
                            {
                                cx.emit(CanvasEvent::Expand {
                                    label: node.label.clone(),
                                });
                            }
                            this.selected = Some(index);
                            this.hovered = Some(index);
                            this.pan.end();
                            // A drag owns the node: stop background chunks so
                            // they cannot overwrite the pointer position.
                            this.cancel_refinement();
                            // Dragging a node pins it: the grab offset keeps
                            // the node under the cursor instead of jumping
                            // its centre to the pointer.
                            if let Some(center) =
                                this.positions.get(&NodeIndex::new(index)).copied()
                            {
                                this.drag = Some((index, world - center));
                            }
                        }
                        None => {
                            this.selected = None;
                            this.pan.begin(local);
                        }
                    }
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
                let Some(local) = this.local(event.position) else {
                    return;
                };
                // Steering the overview recentres the viewport; node drags,
                // pans and hover stay out of the way.
                if this.minimap_drag {
                    this.focus_minimap_at(local);
                    cx.notify();
                    return;
                }
                // An active node drag moves the node and freezes the hover
                // highlight on it; panning and hover stay out of the way.
                if let Some((dragged, offset)) = this.drag {
                    let world = this.camera.viewport_to_world(this.viewport, local);
                    this.positions
                        .insert(NodeIndex::new(dragged), drag_position(world, offset));
                    cx.notify();
                    return;
                }
                if let Some(delta) = this.pan.advance(local) {
                    this.camera.pan_by(delta);
                    cx.notify();
                    return;
                }
                let world = this.camera.viewport_to_world(this.viewport, local);
                let hovered = model::hit_test(&this.topology, &this.positions, world);
                if hovered != this.hovered {
                    this.hovered = hovered;
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _window, cx| {
                    if this.minimap_drag {
                        this.minimap_drag = false;
                        cx.notify();
                    }
                    // Releasing a node commits its pin so later layouts keep
                    // it where the user put it; the arrangement itself no
                    // longer moves. A large force answer resumes background
                    // refinement around the new pin instead of staying at
                    // first-frame quality.
                    if let Some((dragged, _)) = this.drag.take() {
                        this.fixed.insert(NodeIndex::new(dragged));
                        this.maybe_refine_background(cx);
                        cx.notify();
                    }
                    if this.pan.is_active() {
                        this.pan.end();
                        cx.notify();
                    }
                }),
            )
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _window, cx| {
                let Some(local) = this.local(event.position) else {
                    return;
                };
                let lines = match event.delta {
                    ScrollDelta::Lines(delta) => delta.y,
                    ScrollDelta::Pixels(delta) => f32::from(delta.y) / SCROLL_PIXELS_PER_LINE,
                };
                let factor = wheel_zoom_factor(lines);
                if (factor - 1.0).abs() > f32::EPSILON {
                    this.camera.zoom_at(this.viewport, local, factor);
                    cx.notify();
                }
            }))
    }
}

/// Neutral fills used when a node kind is not in the palette.
const DEFAULT_FILL: u32 = 0xf1f5f9;
const DEFAULT_STROKE: u32 = 0x94a3b8;
const IMPACT_STROKE: u32 = 0x2563eb;

/// Fill and border of a node kind, read from the shared node palette.
///
/// The slot comes from the shared short-name mapping so the palette and the
/// future subtitle never disagree; an unknown kind keeps neutral fills.
fn palette(kind: &str) -> (u32, u32) {
    let slot = match model::kind_short_name(kind) {
        "callable" => ("--node-callable-bg", "--node-callable-border"),
        "contract" => ("--node-contract-bg", "--node-contract-border"),
        "type" => ("--node-type-bg", "--node-type-border"),
        "value" => ("--node-value-bg", "--node-value-border"),
        "container" => ("--node-container-bg", "--node-container-border"),
        _ => return (DEFAULT_FILL, DEFAULT_STROKE),
    };
    (packed(slot.0, DEFAULT_FILL), packed(slot.1, DEFAULT_STROKE))
}

/// Packed `0xRRGGBB` value of a node palette token.
fn packed(name: &str, fallback: u32) -> u32 {
    design_tokens::packed(Section::Nodes, name).unwrap_or(fallback)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_separates_callables_from_types() {
        let (callable_fill, _) = palette("function");
        let (type_fill, _) = palette("struct");
        let (fallback, _) = palette("something_new");
        assert_ne!(callable_fill, type_fill);
        assert_eq!(fallback, DEFAULT_FILL);
    }

    #[test]
    fn palette_matches_on_substrings() {
        assert_eq!(palette("instance_method").0, palette("function").0);
        assert_eq!(palette("TypeAlias").0, palette("struct").0);
        assert_eq!(palette("module").0, palette("file").0);
    }
}
