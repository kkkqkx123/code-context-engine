//! Canvas interaction and camera.

use super::*;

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
    pub(crate) fn cancel_refinement(&mut self) {
        self.generation += 1;
        self.refine_task = None;
    }

    /// Panel rectangle of the minimap overview in canvas-local pixels.
    pub(crate) fn minimap_rect(&self) -> Rect {
        model::minimap_panel_rect(self.viewport)
    }

    /// Moves the viewport centre to the model point under a minimap point.
    pub(crate) fn focus_minimap_at(&mut self, point: Point2) {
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
    pub(crate) fn maybe_refine_background(&mut self, cx: &mut Context<Self>) {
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
    pub(crate) fn is_direct(&self, index: usize) -> bool {
        let Some(node) = self.topology.nodes().get(index) else {
            return false;
        };
        model::in_highlight_set(&node.id, &node.label, &self.impact_direct)
    }

    /// True when the node belongs to the transitive impact set.
    pub(crate) fn is_indirect(&self, index: usize) -> bool {
        let Some(node) = self.topology.nodes().get(index) else {
            return false;
        };
        model::in_highlight_set(&node.id, &node.label, &self.impact_indirect)
    }

    /// True when the pair survives the domain filter.
    pub(crate) fn pair_visible(&self, source: usize, target: usize) -> bool {
        let Some(edge) = self.topology.edge_between(source, target) else {
            return true;
        };
        model::domain_visible(&edge.domain, &edge.relation, &self.visible_domains)
    }

    /// Recomputes the cached partition when the answer changed.
    pub(crate) fn refresh_communities(&mut self) {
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
}
