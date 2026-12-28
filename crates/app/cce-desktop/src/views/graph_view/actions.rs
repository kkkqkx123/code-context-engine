//! Panel actions.

use super::*;

impl GraphView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let locale = crate::i18n::locale(cx);
        let seed = cx
            .new(|cx| InputState::new(window, cx).placeholder(t("graph.seedPlaceholder", locale)));
        let target = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t("graph.targetPlaceholder", locale))
        });
        let ids =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("graph.idsPlaceholder", locale)));
        let file = cx
            .new(|cx| InputState::new(window, cx).placeholder(t("graph.filePlaceholder", locale)));
        let depth = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t("graph.depthPlaceholder", locale))
                .default_value("2")
        });
        let preferred_limit = crate::settings::global(cx).graph_limit().to_string();
        let limit = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t("graph.limitPlaceholder", locale))
                .default_value(preferred_limit)
        });
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t("graph.canvas.searchPlaceholder", locale))
        });
        let history = history::entries(HistoryKind::Graph, cx);
        let canvas = cx.new(GraphCanvas::new);
        // A double click on a node re-roots the neighbourhood: the canvas only
        // reports the intent, the panel owns the request.
        cx.subscribe_in(
            &canvas,
            window,
            |this, _, event: &CanvasEvent, window, cx| match event {
                CanvasEvent::Expand { label } => this.expand(label.clone(), window, cx),
            },
        )
        .detach();
        Self {
            seed,
            target,
            ids,
            file,
            depth,
            limit,
            search,
            tab: 0,
            direction: 0,
            level: 0,
            structural: 0,
            result: Load::idle(),
            served_epoch: None,
            history,
            canvas,
            presentation: 0,
            export_scope: 0,
            cluster_enabled: true,
        }
    }

    /// Re-roots the ego query on one node label.
    pub(crate) fn expand(&mut self, label: String, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = 0;
        self.presentation = 1;
        self.seed
            .update(cx, |state, cx| state.set_value(label, window, cx));
        self.run(cx);
    }

    /// Apply a link delivered by another panel.
    ///
    /// An entity seed fills the ego form and runs it; a file link fills the
    /// file field and runs the impact tab, which is the question a file link
    /// asks in practice.
    pub fn on_navigate(&mut self, target: &Target, window: &mut Window, cx: &mut Context<Self>) {
        match target {
            Target::GraphSeed { entity_id, .. } => {
                self.tab = 0;
                let entity_id = entity_id.to_string();
                self.seed
                    .update(cx, |state, cx| state.set_value(entity_id, window, cx));
            }
            Target::GraphFile { file } => {
                self.tab = 5;
                let file = file.to_string();
                self.file
                    .update(cx, |state, cx| state.set_value(file, window, cx));
            }
            _ => return,
        }
        self.run(cx);
    }

    /// Re-run the current inputs on the next refresh tick.
    pub fn replay(&mut self, cx: &mut Context<Self>) {
        if matches!(self.result, Load::Idle) {
            return;
        }
        refresh::touch(PanelKind::Graph, cx);
        self.run(cx);
    }

    pub(crate) fn number(
        &self,
        input: &Entity<InputState>,
        fallback: usize,
        cx: &Context<Self>,
    ) -> usize {
        input
            .read(cx)
            .value()
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|value| *value > 0)
            .unwrap_or(fallback)
    }

    /// Node ceiling for the next query: the input, falling back to the
    /// stored preference on invalid text and clamped into the layout range.
    pub(crate) fn limit_value(&self, cx: &Context<Self>) -> usize {
        let preferred = crate::settings::global(cx).graph_limit();
        clamp_limit(self.number(&self.limit, preferred, cx))
    }

    pub(crate) fn run(&mut self, cx: &mut Context<Self>) {
        let Some(client) = ClientStore::client(cx) else {
            self.result = Load::Failed(request::Failure::disconnected());
            cx.notify();
            return;
        };
        let Some(project_id) = AppState::global(cx).read(cx).active_project_id() else {
            self.result = Load::Failed(request::Failure {
                key: "error.noProject",
                detail: SharedString::default(),
                candidates: Vec::new(),
                ..Default::default()
            });
            cx.notify();
            return;
        };

        let seed = self.seed.read(cx).value().trim().to_string();
        let target = self.target.read(cx).value().trim().to_string();
        let ids = crate::services::split_list(&self.ids.read(cx).value());
        let file = self.file.read(cx).value().trim().to_string();
        let depth = self.number(&self.depth, 2, cx);
        let limit = self.limit_value(cx);
        let direction = EGO_DIRECTIONS[self.direction.min(EGO_DIRECTIONS.len() - 1)].to_string();
        let level = CYCLE_LEVELS[self.level.min(CYCLE_LEVELS.len() - 1)].to_string();
        let structural = STRUCTURAL_KINDS[self.structural.min(STRUCTURAL_KINDS.len() - 1)];
        let tab = self.tab;

        if matches!(tab, 0 | 1 | 5 | 7 | 8) && seed.is_empty() {
            self.result = Load::Failed(request::Failure {
                key: "graph.seedRequired",
                detail: SharedString::default(),
                candidates: Vec::new(),
                ..Default::default()
            });
            cx.notify();
            return;
        }
        if tab == 1 && target.is_empty() {
            self.result = Load::Failed(request::Failure {
                key: "graph.targetRequired",
                detail: SharedString::default(),
                candidates: Vec::new(),
                ..Default::default()
            });
            cx.notify();
            return;
        }
        if tab == 2 && ids.is_empty() {
            self.result = Load::Failed(request::Failure {
                key: "graph.idsRequired",
                detail: SharedString::default(),
                candidates: Vec::new(),
                ..Default::default()
            });
            cx.notify();
            return;
        }
        if matches!(tab, 5 | 6) && file.is_empty() {
            self.result = Load::Failed(request::Failure {
                key: "graph.fileRequired",
                detail: SharedString::default(),
                candidates: Vec::new(),
                ..Default::default()
            });
            cx.notify();
            return;
        }

        match tab {
            0 => history::push(HistoryKind::Graph, &seed, cx),
            2 => history::push(HistoryKind::Graph, &ids.join(","), cx),
            5 | 6 => history::push(HistoryKind::Graph, &file, cx),
            _ => history::push(HistoryKind::Graph, &seed, cx),
        }
        self.history = history::entries(HistoryKind::Graph, cx);

        let task = match tab {
            0 => {
                let task =
                    graph_service::ego(cx, client, project_id, seed, depth, direction, limit);
                Erased::Subgraph(task)
            }
            1 => {
                let task = graph_service::path(cx, client, project_id, seed, target, depth);
                Erased::Path(task)
            }
            2 => Erased::Subgraph(graph_service::subgraph(cx, client, project_id, ids, limit)),
            3 => Erased::Components(graph_service::components(cx, client, project_id, limit)),
            4 => Erased::Cycles(graph_service::cycles(cx, client, project_id, level, limit)),
            5 => Erased::Impact(graph_service::impact(cx, client, project_id, file)),
            6 => Erased::Module(graph_service::module(cx, client, project_id, file)),
            7 => Erased::Structural(graph_service::structural(
                cx,
                client,
                project_id,
                seed,
                structural.to_string(),
            )),
            8 => Erased::EntityImpact(graph_service::entity_impact(
                cx, client, project_id, seed, depth,
            )),
            _ => Erased::Subgraph(graph_service::export(cx, client, project_id, limit)),
        };
        self.result.begin();
        cx.notify();

        match task {
            Erased::Subgraph(task) => self.await_into(cx, task, GraphAnswer::Subgraph),
            Erased::Path(task) => self.await_into(cx, task, GraphAnswer::Path),
            Erased::Components(task) => self.await_into(cx, task, GraphAnswer::Components),
            Erased::Cycles(task) => self.await_into(cx, task, GraphAnswer::Cycles),
            Erased::Impact(task) => self.await_into(cx, task, GraphAnswer::Impact),
            Erased::EntityImpact(task) => self.await_into(cx, task, GraphAnswer::EntityImpact),
            Erased::Module(task) => self.await_into(cx, task, GraphAnswer::Module),
            Erased::Structural(task) => self.await_into(cx, task, GraphAnswer::Structural),
        }
    }

    pub(crate) fn await_into<T: 'static>(
        &mut self,
        cx: &mut Context<Self>,
        task: gpui_kit::Task<Result<T, cce_client::ClientError>>,
        wrap: impl FnOnce(T) -> GraphAnswer + 'static,
    ) {
        request::spawn_into(cx, task, move |this, outcome, cx| {
            match outcome {
                Ok(value) => {
                    let answer = wrap(value);
                    this.served_epoch = answer.relation_epoch();
                    let epoch = this.served_epoch;
                    AppState::global(cx).update(cx, |state, cx| state.note_epoch(epoch, cx));
                    this.sync_canvas(&answer, cx);
                    this.result = Load::Ready(answer);
                }
                Err(error) => {
                    this.served_epoch = None;
                    this.result = Load::Failed(request::Failure::from_error(&error));
                }
            }
            cx.notify();
        });
    }

    /// Hands the topology of one answer to the canvas.
    ///
    /// Only the two answers that carry nodes and edges feed the canvas; the
    /// other families keep whatever the last drawn topology was, so switching
    /// tabs does not blank the picture the user is reading. Impact answers
    /// overlay their dependent sets on the retained picture instead.
    pub(crate) fn sync_canvas(&mut self, answer: &GraphAnswer, cx: &mut Context<Self>) {
        match answer {
            GraphAnswer::Impact(response) => {
                let direct = response.direct_dependents.clone();
                let indirect = response.indirect_dependents.clone();
                self.canvas
                    .update(cx, |canvas, cx| canvas.set_impact(direct, indirect, cx));
                return;
            }
            GraphAnswer::EntityImpact(response) => {
                let direct = response.direct_dependents.clone();
                let indirect = response.indirect_dependents.clone();
                self.canvas
                    .update(cx, |canvas, cx| canvas.set_impact(direct, indirect, cx));
                return;
            }
            _ => {}
        }
        let topology = match answer {
            GraphAnswer::Subgraph(response) => {
                Topology::from_answer(&response.nodes, &response.edges)
            }
            GraphAnswer::Path(response) if response.path_found => {
                Topology::from_answer(&response.nodes, &response.edges)
            }
            _ => return,
        };
        let limit = self.limit_value(cx);
        let (topology, dropped) = topology.capped(limit);
        self.canvas
            .update(cx, |canvas, cx| canvas.set_topology(topology, dropped, cx));
    }

    /// Write the graph as a PNG into the download directory.
    ///
    /// The scope follows the panel selector: the whole graph or the live
    /// viewport. Export is deliberately a plain file write: no new
    /// dependency and no window-level dialog, and the resulting path is
    /// reported in a toast so the caller can find it.
    pub(crate) fn export_png(&self, cx: &mut Context<Self>) {
        let scope = if self.export_scope == 1 {
            compograph_render::ExportScope::Viewport
        } else {
            compograph_render::ExportScope::FullGraph
        };
        let Some(bytes) = self.canvas.read(cx).export_png(scope) else {
            toast::push_tone(
                t("graph.canvas.exportEmpty", locale(cx)),
                crate::components::toast::ToastTone::Warning,
                cx,
            );
            return;
        };
        let name = format!("cce-graph-{}.png", time::file_stamp(time::unix_seconds()));
        let mut path = export_service::export_dir().join(name);
        let mut sequence = 2;
        while path.exists() {
            path = export_service::export_dir().join(format!(
                "cce-graph-{}-{}.png",
                time::file_stamp(time::unix_seconds()),
                sequence
            ));
            sequence += 1;
        }
        match std::fs::write(&path, bytes) {
            Ok(()) => toast::push(path.display().to_string(), true, cx),
            Err(_) => toast::push(t("graph.canvas.exportFailed", locale(cx)), false, cx),
        }
    }

    /// True when the answer has topology the canvas can draw.
    pub(crate) fn has_topology(answer: &GraphAnswer) -> bool {
        match answer {
            GraphAnswer::Subgraph(response) => !response.nodes.is_empty(),
            GraphAnswer::Path(response) => response.path_found && !response.nodes.is_empty(),
            _ => false,
        }
    }
}
