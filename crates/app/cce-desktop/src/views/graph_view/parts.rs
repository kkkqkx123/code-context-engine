//! Panel render fragments.

use super::*;

impl GraphView {
    /// Epoch line under the form.
    ///
    /// While the answer is still current this is the static explanation the
    /// panel always carried. Once the server's relation epoch moved past the
    /// one this answer was served from, it becomes a warning plus an explicit
    /// replay button instead of an automatic reload.
    pub(crate) fn render_epoch_row(
        &self,
        locale: crate::settings::Locale,
        cx: &mut Context<Self>,
    ) -> Div {
        let current = AppState::global(cx).read(cx).epoch();
        match stale_epoch(self.served_epoch, current, locale, cx) {
            Some(banner) => h_flex()
                .gap_2()
                .items_center()
                .child(banner.flex_1())
                .child(
                    Button::new("graph-replay")
                        .small()
                        .label(t("common.replay", locale))
                        .on_click(cx.listener(|this, _, _, cx| this.replay(cx))),
                ),
            None => div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(SharedString::from(t("graph.epochNote", locale))),
        }
    }

    pub(crate) fn render_answer(&self, answer: &GraphAnswer, cx: &mut Context<Self>) -> AnyElement {
        let locale = locale(cx);
        match answer {
            GraphAnswer::Subgraph(response) => {
                self.render_subgraph(&response.nodes, &response.edges, response.truncated, cx)
            }
            GraphAnswer::Path(response) => {
                if !response.path_found {
                    return empty_state(
                        t("graph.noPath", locale),
                        Some(SharedString::from(format!(
                            "epoch {}",
                            response.relation.relation_epoch
                        ))),
                        None,
                        cx,
                    )
                    .into_any_element();
                }
                self.render_subgraph(&response.nodes, &response.edges, false, cx)
            }
            GraphAnswer::Components(response) => {
                let columns = [
                    Column::fixed("#", 50.0),
                    Column::grow(t("graph.colMembers", locale)),
                ];
                let rows: Vec<Vec<Cell>> = response
                    .components
                    .iter()
                    .enumerate()
                    .map(|(index, members)| {
                        vec![
                            Cell::muted(SharedString::from((index + 1).to_string())),
                            Cell::new(SharedString::from(members.join(", "))),
                        ]
                    })
                    .collect();
                self.grid_block(
                    &columns,
                    &rows,
                    Some(format!("{} components", response.total_components)),
                    cx,
                )
            }
            GraphAnswer::Cycles(response) => {
                let columns = [
                    Column::fixed("#", 50.0),
                    Column::grow(t("graph.colMembers", locale)),
                ];
                let rows: Vec<Vec<Cell>> = response
                    .cycles
                    .iter()
                    .enumerate()
                    .map(|(index, cycle)| {
                        vec![
                            Cell::muted(SharedString::from((index + 1).to_string())),
                            Cell::new(SharedString::from(cycle.members.join(" → "))),
                        ]
                    })
                    .collect();
                self.grid_block(
                    &columns,
                    &rows,
                    Some(format!(
                        "{} · {} · truncated={}",
                        response.page.returned, response.level, response.page.truncated
                    )),
                    cx,
                )
            }
            GraphAnswer::Impact(response) => self.impact_block(
                &response.direct_dependents,
                &response.indirect_dependents,
                format!(
                    "{} · impact {:.2}",
                    response.changed_file, response.impact_score
                ),
                cx,
            ),
            GraphAnswer::EntityImpact(response) => self.impact_block(
                &response.direct_dependents,
                &response.indirect_dependents,
                format!(
                    "{} · impact {:.2}",
                    response.changed_entity, response.impact_score
                ),
                cx,
            ),
            GraphAnswer::Module(response) => {
                let columns = [
                    Column::fixed(t("graph.colRelation", locale), 220.0),
                    Column::grow(t("graph.colTarget", locale)),
                    Column::fixed(t("graph.colDomain", locale), 110.0),
                ];
                let rows: Vec<Vec<Cell>> = response
                    .imports
                    .iter()
                    .map(|relation| {
                        vec![
                            Cell::new(SharedString::from(relation.relation.clone())),
                            Cell::new(SharedString::from(relation.target.clone())),
                            Cell::muted(SharedString::from(relation.domain.clone())),
                        ]
                    })
                    .collect();
                self.grid_block(
                    &columns,
                    &rows,
                    Some(format!(
                        "{} · {} exports · {} caller files",
                        response.file,
                        response.exports.len(),
                        response.caller_files.len()
                    )),
                    cx,
                )
            }
            GraphAnswer::Structural(response) => {
                let columns = [
                    Column::grow(t("graph.colLabel", locale)),
                    Column::fixed(t("graph.colRelation", locale), 220.0),
                    Column::grow(t("graph.colFile", locale)),
                ];
                let rows: Vec<Vec<Cell>> = response
                    .relations
                    .iter()
                    .map(|relation| {
                        vec![
                            Cell::new(SharedString::from(relation.label.clone())),
                            Cell::new(SharedString::from(relation.relation.clone())),
                            Cell::muted(SharedString::from(relation.source_file.clone())),
                        ]
                    })
                    .collect();
                self.grid_block(
                    &columns,
                    &rows,
                    Some(format!(
                        "{} · {} · {} relations",
                        response.kind, response.direction, response.total_relations
                    )),
                    cx,
                )
            }
        }
    }

    pub(crate) fn grid_block(
        &self,
        columns: &[Column],
        rows: &[Vec<Cell>],
        summary: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let locale = locale(cx);
        if rows.is_empty() {
            return empty_state(
                t("graph.noRows", locale),
                summary.map(SharedString::from),
                None,
                cx,
            )
            .into_any_element();
        }
        let mut block = surface(cx);
        if let Some(summary) = summary {
            block = block.child(hint(SharedString::from(summary), cx));
        }
        block
            .child(data_grid(PanelKind::Graph, columns, rows, &mut *cx))
            .into_any_element()
    }

    /// Shared rendering for file and entity impact answers.
    pub(crate) fn impact_block(
        &self,
        direct: &[String],
        indirect: &[String],
        caption: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let locale = locale(cx);
        let columns = [
            Column::grow(t("graph.colDependent", locale)),
            Column::fixed(t("graph.colHop", locale), 80.0),
        ];
        let mut rows: Vec<Vec<Cell>> = Vec::new();
        for dependent in direct {
            rows.push(vec![
                Cell::new(SharedString::from(dependent.clone())),
                Cell::toned(SharedString::from("1"), Tone::Warning),
            ]);
        }
        for dependent in indirect {
            rows.push(vec![
                Cell::new(SharedString::from(dependent.clone())),
                Cell::muted(SharedString::from("2+")),
            ]);
        }
        self.grid_block(&columns, &rows, Some(caption), cx)
    }

    pub(crate) fn render_subgraph(
        &self,
        nodes: &[cce_api::models::GraphNode],
        edges: &[cce_api::models::GraphEdge],
        truncated: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let locale = locale(cx);
        let node_columns = [
            Column::grow(t("graph.colLabel", locale)),
            Column::fixed(t("graph.colKind", locale), 100.0),
            Column::grow(t("graph.colFile", locale)),
            Column::fixed(t("graph.colLocation", locale), 100.0),
        ];
        let node_rows: Vec<Vec<Cell>> = nodes
            .iter()
            .map(|node| {
                vec![
                    Cell::new(SharedString::from(node.label.clone())),
                    Cell::toned(SharedString::from(node.kind.clone()), Tone::Info),
                    Cell::muted(SharedString::from(node.source_file.clone())),
                    Cell::muted(SharedString::from(node.source_location.clone())),
                ]
            })
            .collect();

        let edge_columns = [
            Column::grow(t("graph.colSource", locale)),
            Column::fixed(t("graph.colRelation", locale), 180.0),
            Column::grow(t("graph.colTarget", locale)),
            Column::fixed(t("graph.colConfidence", locale), 100.0),
        ];
        let edge_rows: Vec<Vec<Cell>> = edges
            .iter()
            .map(|edge| {
                vec![
                    Cell::new(SharedString::from(edge.source.clone())),
                    Cell::new(SharedString::from(edge.relation.clone())),
                    Cell::new(SharedString::from(edge.target.clone())),
                    Cell::muted(SharedString::from(edge.confidence.clone())),
                ]
            })
            .collect();

        let summary = format!(
            "{} nodes · {} edges{}",
            nodes.len(),
            edges.len(),
            if truncated { " · truncated" } else { "" }
        );
        v_flex()
            .gap_3()
            .w_full()
            .child(hint(SharedString::from(summary), cx))
            .child(surface(cx).child(data_grid(
                PanelKind::Graph,
                &node_columns,
                &node_rows,
                &mut *cx,
            )))
            .child(surface(cx).child(data_grid(
                PanelKind::Graph,
                &edge_columns,
                &edge_rows,
                &mut *cx,
            )))
            .into_any_element()
    }

    pub(crate) fn render_secondary_inputs(&self, cx: &mut Context<Self>) -> AnyElement {
        let locale = locale(cx);
        match self.tab {
            1 => field(t("graph.target", locale), Input::new(&self.target), cx).into_any_element(),
            2 => field(t("graph.ids", locale), Input::new(&self.ids), cx).into_any_element(),
            5 | 6 => field(t("graph.file", locale), Input::new(&self.file), cx).into_any_element(),
            4 => h_flex()
                .gap_3()
                .items_center()
                .child(hint(t("graph.level", locale), cx))
                .child(choice_row(
                    "graph-level",
                    &LEVEL_KEYS,
                    self.level,
                    |this: &mut Self, index| this.level = index,
                    cx,
                ))
                .into_any_element(),
            7 => h_flex()
                .gap_3()
                .items_center()
                .child(hint(t("graph.structuralKind", locale), cx))
                .child(choice_row(
                    "graph-structural",
                    &STRUCTURAL_KEYS,
                    self.structural,
                    |this: &mut Self, index| this.structural = index,
                    cx,
                ))
                .into_any_element(),
            _ => div().into_any_element(),
        }
    }

    /// Presentation switch plus the canvas controls that only apply to it.
    pub(crate) fn render_presentation_row(&self, cx: &mut Context<Self>) -> Div {
        let locale = locale(cx);
        let mut row = h_flex()
            .gap_3()
            .items_center()
            .flex_wrap()
            .child(choice_row(
                "graph-presentation",
                &PRESENTATION_KEYS,
                self.presentation,
                |this: &mut Self, index| this.presentation = index,
                cx,
            ));
        if self.presentation == 1 {
            row = row
                .child(self.render_layout_buttons(cx))
                .child(choice_row(
                    "graph-export-scope",
                    &SCOPE_KEYS,
                    self.export_scope,
                    |this: &mut Self, index| this.export_scope = index,
                    cx,
                ))
                .child({
                    let mut cluster = Button::new("graph-canvas-cluster")
                        .small()
                        .label(t("graph.canvas.cluster", locale))
                        .selected(self.cluster_enabled)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.cluster_enabled = !this.cluster_enabled;
                            let enabled = this.cluster_enabled;
                            this.canvas
                                .update(cx, |canvas, cx| canvas.set_cluster_enabled(enabled, cx));
                        }));
                    cluster = if self.cluster_enabled {
                        cluster.primary()
                    } else {
                        cluster.ghost()
                    };
                    cluster
                })
                .child(
                    Button::new("graph-canvas-zoom-in")
                        .small()
                        .ghost()
                        .label(t("graph.canvas.zoomIn", locale))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.canvas.update(cx, |canvas, cx| canvas.zoom_in(cx));
                        })),
                )
                .child(
                    Button::new("graph-canvas-zoom-out")
                        .small()
                        .ghost()
                        .label(t("graph.canvas.zoomOut", locale))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.canvas.update(cx, |canvas, cx| canvas.zoom_out(cx));
                        })),
                )
                .child(
                    Button::new("graph-canvas-fit")
                        .small()
                        .ghost()
                        .label(t("graph.canvas.fit", locale))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.canvas.update(cx, |canvas, cx| {
                                canvas.fit();
                                cx.notify();
                            });
                        })),
                )
                .child(
                    Button::new("graph-canvas-export")
                        .small()
                        .ghost()
                        .label(t("graph.canvas.export", locale))
                        .on_click(cx.listener(|this, _, _, cx| this.export_png(cx))),
                )
                .child({
                    let enabled = self.canvas.read(cx).show_edge_labels();
                    let mut toggle = Button::new("graph-canvas-edge-labels")
                        .small()
                        .label(t("graph.canvas.edgeLabels", locale))
                        .selected(enabled)
                        .on_click(cx.listener(|this, _, _, cx| {
                            let enabled = !this.canvas.read(cx).show_edge_labels();
                            this.canvas
                                .update(cx, |canvas, cx| canvas.set_show_edge_labels(enabled, cx));
                        }));
                    toggle = if enabled {
                        toggle.primary()
                    } else {
                        toggle.ghost()
                    };
                    toggle
                });
        }
        row
    }

    /// Domain visibility toggles plus the canvas search field.
    ///
    /// Domain toggles only hide edges on the picture; the working set
    /// stays complete so expansion keeps its full context. Search dims
    /// non-matching nodes and edges once the needle reaches two chars.
    pub(crate) fn render_filter_row(&self, cx: &mut Context<Self>) -> Div {
        use crate::graph::model::DOMAIN_ORDER;
        let locale = locale(cx);
        let visible = self.canvas.read(cx).visible_domains().to_vec();
        let mut row = h_flex().gap_1().items_center().flex_wrap();
        for domain in DOMAIN_ORDER {
            let active = visible.iter().any(|entry| entry == domain);
            let name = domain.to_string();
            let mut button = Button::new(format!("graph-domain-{domain}"))
                .small()
                .label(SharedString::from(domain))
                .selected(active)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let mut next = this.canvas.read(cx).visible_domains().to_vec();
                    if next.iter().any(|entry| entry == &name) {
                        next.retain(|entry| entry != &name);
                    } else {
                        next.push(name.clone());
                    }
                    this.canvas
                        .update(cx, |canvas, cx| canvas.set_visible_domains(next, cx));
                }));
            button = if active {
                button.primary()
            } else {
                button.ghost()
            };
            row = row.child(button);
        }
        row.child(field(
            t("graph.canvas.search", locale),
            Input::new(&self.search),
            cx,
        ))
        .child(
            Button::new("graph-canvas-search-apply")
                .small()
                .ghost()
                .label(t("graph.canvas.applyFilter", locale))
                .on_click(cx.listener(|this, _, _, cx| {
                    let needle = this.search.read(cx).value().trim().to_string();
                    this.canvas
                        .update(cx, |canvas, cx| canvas.set_search(needle, cx));
                })),
        )
        .child(
            Button::new("graph-canvas-focus-matches")
                .small()
                .ghost()
                .label(t("graph.canvas.focusMatches", locale))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.canvas.update(cx, |canvas, cx| {
                        canvas.focus_matches(cx);
                    });
                })),
        )
    }

    /// Layout family buttons for the canvas.
    ///
    /// Built by hand instead of with `choice_row` because switching a layout
    /// has to reach the canvas entity, and that row's setter only sees the
    /// panel. Switching to a deterministic family clears dragged pins, which
    /// the toast calls out so the cleared arrangement does not surprise.
    pub(crate) fn render_layout_buttons(&self, cx: &mut Context<Self>) -> Div {
        let locale = locale(cx);
        let current = self.canvas.read(cx).layout_kind();
        let mut row = h_flex().gap_1().items_center();
        for (index, kind) in LayoutKind::ALL.into_iter().enumerate() {
            let active = kind == current;
            let mut button = Button::new(format!("graph-layout-{index}"))
                .small()
                .label(t(kind.key(), locale))
                .selected(active)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let had_pins = this.canvas.read(cx).pinned_count() > 0;
                    this.canvas
                        .update(cx, |canvas, cx| canvas.set_layout(kind, cx));
                    if had_pins && !pins_survive_layout(kind) {
                        toast::push_tone(
                            t("graph.canvas.pinnedCleared", locale),
                            crate::components::toast::ToastTone::Info,
                            cx,
                        );
                    }
                }));
            button = if active {
                button.primary()
            } else {
                button.ghost()
            };
            row = row.child(button);
        }
        row
    }

    /// Canvas block: the picture, the gesture hint and the node inspector.
    pub(crate) fn render_canvas_panel(
        &self,
        answer: &GraphAnswer,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let locale = locale(cx);
        if !Self::has_topology(answer) {
            return empty_state(
                t("graph.canvas.noTopology", locale),
                Some(SharedString::from(t("graph.canvas.noTopologyHint", locale))),
                None,
                cx,
            )
            .into_any_element();
        }
        let theme = cx.theme();
        surface(cx)
            .child(
                div()
                    .h(px(CANVAS_HEIGHT))
                    .w_full()
                    .overflow_hidden()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(theme.border)
                    .child(self.canvas.clone()),
            )
            .child(hint(
                SharedString::from(t("graph.canvas.gestures", locale)),
                cx,
            ))
            .child(self.render_legend(cx))
            .child({
                let dropped = self.canvas.read(cx).dropped_nodes();
                if dropped == 0 {
                    div().into_any_element()
                } else {
                    hint(
                        SharedString::from(format!(
                            "{}: {}",
                            t("graph.canvas.dropped", locale),
                            dropped
                        )),
                        cx,
                    )
                    .into_any_element()
                }
            })
            .child(self.render_inspector(cx))
            .into_any_element()
    }

    /// Colour legend: kind channels, then one swatch row per community.
    ///
    /// Each swatch reuses the fill the canvas paints, so the legend and the
    /// canvas speak one colour language. The rows cap at a fixed count with
    /// a trailing remainder instead of exploding on fragmented partitions.
    pub(crate) fn render_legend(&self, cx: &mut Context<Self>) -> Div {
        let locale = locale(cx);
        let types_line = format!(
            "{}: callable(round) \u{b7} contract(hex) \u{b7} type(square) \u{b7} value(ellipse) \u{b7} container(oct) \u{b7} external(diamond)",
            t("graph.canvas.legendTypes", locale)
        );
        let mut column = v_flex()
            .gap_1()
            .child(hint(SharedString::from(types_line), cx));
        let communities = self.canvas.read(cx).community_legend();
        if !communities.is_empty() {
            column = column.child(hint(
                SharedString::from(t("graph.canvas.legendClusters", locale)),
                cx,
            ));
            let shown = communities.len().min(LEGEND_MAX_COMMUNITIES);
            let mut row = h_flex().gap_2().items_center().flex_wrap();
            for (hub, size, fill) in communities.iter().take(shown) {
                let swatch: Hsla = rgb(*fill).into();
                row = row.child(
                    h_flex()
                        .gap_1()
                        .items_center()
                        .child(div().w(px(8.0)).h(px(8.0)).rounded(px(4.0)).bg(swatch))
                        .child(hint(SharedString::from(format!("{hub} ({size})")), cx)),
                );
            }
            if communities.len() > shown {
                row = row.child(hint(
                    SharedString::from(format!(
                        "+{} {}",
                        communities.len() - shown,
                        t("graph.canvas.legendMore", locale)
                    )),
                    cx,
                ));
            }
            column = column.child(row);
        }
        column
    }

    /// Selected node details, with the two links a node selection implies.
    pub(crate) fn render_inspector(&self, cx: &mut Context<Self>) -> Div {
        let locale = locale(cx);
        let (selected, outgoing, incoming) = {
            let canvas = self.canvas.read(cx);
            let (out, inc) = canvas.selected_neighbours();
            (
                canvas.selected_node().cloned(),
                out.into_iter()
                    .map(|node| (node.id.clone(), node.label.clone()))
                    .collect::<Vec<_>>(),
                inc.into_iter()
                    .map(|node| (node.id.clone(), node.label.clone()))
                    .collect::<Vec<_>>(),
            )
        };
        let Some(node) = selected else {
            return hint(SharedString::from(t("graph.canvas.selectHint", locale)), cx);
        };
        let location = format!("{}:{}", node.file, node.location);
        let title = node.label.clone();

        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .flex_wrap()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(SharedString::from(title.clone())),
                    )
                    .child(hint(SharedString::from(node.kind.clone()), cx))
                    .child(hint(SharedString::from(location), cx))
                    .child(
                        Button::new("graph-canvas-entity")
                            .small()
                            .ghost()
                            .label(t("graph.canvas.openEntity", locale))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let Some(node) = this.canvas.read(cx).selected_node().cloned()
                                else {
                                    return;
                                };
                                AppState::global(cx).update(cx, |state, cx| {
                                    state.navigate(
                                        Target::Entity {
                                            id: SharedString::from(node.id),
                                        },
                                        cx,
                                    )
                                });
                            })),
                    )
                    .child(
                        Button::new("graph-canvas-expand")
                            .small()
                            .ghost()
                            .label(t("graph.canvas.expand", locale))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.expand(title.clone(), window, cx);
                            })),
                    ),
            )
            .child(self.neighbour_row(
                SharedString::from(format!(
                    "{} {}",
                    t("graph.canvas.out", locale),
                    outgoing.len()
                )),
                &outgoing,
                cx,
            ))
            .child(self.neighbour_row(
                SharedString::from(format!(
                    "{} {}",
                    t("graph.canvas.in", locale),
                    incoming.len()
                )),
                &incoming,
                cx,
            ))
    }

    /// One neighbour direction row: a count plus up to eight jump buttons.
    pub(crate) fn neighbour_row(
        &self,
        caption: SharedString,
        neighbours: &[(String, String)],
        cx: &mut Context<Self>,
    ) -> Div {
        let mut row = h_flex()
            .gap_1()
            .items_center()
            .flex_wrap()
            .child(hint(caption, cx));
        if neighbours.is_empty() {
            return row.child(hint(SharedString::from("—"), cx));
        }
        for (id, label) in neighbours.iter().take(8) {
            let target = if id.is_empty() {
                label.clone()
            } else {
                id.clone()
            };
            let expand_label = label.clone();
            let focus_target = target.clone();
            row = row
                .child(
                    Button::new(format!("graph-neighbour-{target}"))
                        .small()
                        .ghost()
                        .label(SharedString::from(label.clone()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.canvas.update(cx, |canvas, cx| {
                                canvas.center_on_label(&focus_target, cx);
                            });
                        })),
                )
                .child(
                    Button::new(format!("graph-neighbour-expand-{target}"))
                        .small()
                        .ghost()
                        .label(SharedString::from("↗"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.expand(expand_label.clone(), window, cx);
                        })),
                );
        }
        if neighbours.len() > 8 {
            row = row.child(hint(SharedString::from("…"), cx));
        }
        row
    }
}
