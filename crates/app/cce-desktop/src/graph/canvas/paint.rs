//! Canvas painting and styling.

use super::*;

impl GraphCanvas {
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
    pub(crate) fn containers(&self) -> Vec<PaintedContainer> {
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

    pub(crate) fn zoom(&mut self, factor: f32, cx: &mut Context<Self>) {
        let anchor = Point2::new(self.viewport.x / 2.0, self.viewport.y / 2.0);
        self.camera.zoom_at(self.viewport, anchor, factor);
        cx.notify();
    }

    /// Pointer position in canvas-local logical pixels.
    pub(crate) fn local(&self, position: gpui_kit::Point<Pixels>) -> Option<Point2> {
        let bounds = self.bounds?;
        Some(Point2::new(
            f32::from(position.x - bounds.origin.x),
            f32::from(position.y - bounds.origin.y),
        ))
    }

    pub(crate) fn measure(&mut self, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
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
    pub(crate) fn node_colors(&self, index: usize) -> (u32, u32) {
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

    pub(crate) fn node_style(&self, node: NodeIndex) -> NodeStyle {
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
    pub(crate) fn highlighted(&self, source: NodeIndex, target: NodeIndex) -> bool {
        self.selected
            .is_some_and(|selected| selected == source.index() || selected == target.index())
    }

    pub(crate) fn edge_style(&self, source: NodeIndex, target: NodeIndex) -> EdgeStyle {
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

    pub(crate) fn node_label(&self, node: NodeIndex) -> Option<String> {
        self.topology
            .nodes()
            .get(node.index())
            .map(|node| node.label.clone())
    }

    /// Short type name drawn under the node label.
    pub(crate) fn node_content(&self, node: NodeIndex) -> Option<NodeContent> {
        let kind = &self.topology.nodes().get(node.index())?.kind;
        Some(NodeContent {
            icon: None,
            subtitle: Some(model::kind_short_name(kind).to_string()),
            badge: None,
            badge_tone: None,
        })
    }

    pub(crate) fn edge_label(&self, source: NodeIndex, target: NodeIndex) -> Option<String> {
        if !self.show_edge_labels && !self.highlighted(source, target) {
            return None;
        }
        self.relations
            .get(&(source.index(), target.index()))
            .cloned()
    }

    /// Node indices whose body overlaps the viewport.
    pub(crate) fn visible(&self) -> Vec<NodeIndex> {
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
