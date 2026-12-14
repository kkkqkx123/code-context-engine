//! Canvas render entry.

use super::*;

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
