//! Panel actions.

use super::*;

impl EntityView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let locale = crate::i18n::locale(cx);
        let symbol = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t("entity.symbolPlaceholder", locale))
        });
        let target = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t("entity.targetPlaceholder", locale))
        });
        let lookup = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t("entity.lookupPlaceholder", locale))
        });
        let depth = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t("entity.depthPlaceholder", locale))
                .default_value("3")
        });
        let limit = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t("entity.limitPlaceholder", locale))
                .default_value("20")
        });
        let prefix = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t("entity.prefixPlaceholder", locale))
        });
        let domains = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t("entity.domainsPlaceholder", locale))
        });
        let category = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t("entity.categoryPlaceholder", locale))
                .default_value("stdlib")
        });
        let history = history::entries(HistoryKind::Entity, cx);
        Self {
            symbol,
            target,
            lookup,
            depth,
            limit,
            prefix,
            domains,
            category,
            detail: Load::idle(),
            tab: 0,
            direction: 0,
            exclude_tests: false,
            include_external: true,
            served_epoch: None,
            answer: Load::idle(),
            matches: Load::idle(),
            history,
        }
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

    pub(crate) fn lookup_symbol(&mut self, cx: &mut Context<Self>) {
        let Some(client) = ClientStore::client(cx) else {
            self.matches = Load::Failed(request::Failure::disconnected());
            cx.notify();
            return;
        };
        let Some(project_id) = AppState::global(cx).read(cx).active_project_id() else {
            self.matches = Load::Failed(request::Failure {
                key: "error.noProject",
                detail: SharedString::default(),
                candidates: Vec::new(),
                ..Default::default()
            });
            cx.notify();
            return;
        };
        let query = self.lookup.read(cx).value().trim().to_string();
        if query.is_empty() {
            return;
        }
        self.matches.begin();
        cx.notify();
        let task = search_service::run_entity(cx, client, project_id, query, 20);
        request::spawn_into(cx, task, |this, outcome, cx| {
            this.matches = Load::settle(outcome);
            cx.notify();
        });
    }

    /// Relation filters as the wire wants them.
    pub(crate) fn filter(&self, cx: &Context<Self>) -> ChainFilter {
        ChainFilter {
            exclude_tests: self.exclude_tests,
            directory_prefix: crate::services::optional_text(&self.prefix.read(cx).value()),
            domains: crate::services::split_list(&self.domains.read(cx).value()),
            include_external: self.include_external,
        }
    }

    /// Record a finished answer and the epoch it was served from.
    pub(crate) fn finish(
        &mut self,
        outcome: Result<EntityAnswer, cce_client::ClientError>,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(answer) => {
                self.served_epoch = answer.relation_epoch();
                let epoch = self.served_epoch;
                AppState::global(cx).update(cx, |state, cx| state.note_epoch(epoch, cx));
                self.answer = Load::Ready(answer);
            }
            Err(error) => {
                self.served_epoch = None;
                self.answer = Load::Failed(request::Failure::from_error(&error));
            }
        }
    }

    /// Load a symbol handed over by another panel.
    pub fn on_navigate(&mut self, target: &Target, window: &mut Window, cx: &mut Context<Self>) {
        let Target::Entity { id } = target else {
            return;
        };
        let id = id.to_string();
        self.symbol
            .update(cx, |state, cx| state.set_value(id, window, cx));
        self.tab = 0;
        self.run(cx);
    }

    /// Re-run the current answer on the next refresh tick.
    pub fn replay(&mut self, cx: &mut Context<Self>) {
        if matches!(self.answer, Load::Idle) {
            return;
        }
        refresh::touch(PanelKind::Entities, cx);
        self.run(cx);
    }

    pub(crate) fn use_match(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.symbol
            .update(cx, |state, cx| state.set_value(id, window, cx));
        self.tab = 0;
        self.run(cx);
    }

    pub(crate) fn run(&mut self, cx: &mut Context<Self>) {
        let Some(client) = ClientStore::client(cx) else {
            self.answer = Load::Failed(request::Failure::disconnected());
            cx.notify();
            return;
        };
        let Some(project_id) = AppState::global(cx).read(cx).active_project_id() else {
            self.answer = Load::Failed(request::Failure {
                key: "error.noProject",
                detail: SharedString::default(),
                candidates: Vec::new(),
                ..Default::default()
            });
            cx.notify();
            return;
        };
        let symbol = self.symbol.read(cx).value().trim().to_string();
        let target = crate::services::optional_text(&self.target.read(cx).value());
        if symbol.is_empty() {
            self.answer = Load::Failed(request::Failure {
                key: "entity.symbolRequired",
                detail: SharedString::default(),
                candidates: Vec::new(),
                ..Default::default()
            });
            cx.notify();
            return;
        }
        let depth = self.number(&self.depth, 3, cx);
        let limit = self.number(&self.limit, 20, cx);
        let direction =
            CHAIN_DIRECTIONS[self.direction.min(CHAIN_DIRECTIONS.len() - 1)].to_string();
        let tab = self.tab;

        history::push(HistoryKind::Entity, &symbol, cx);
        self.history = history::entries(HistoryKind::Entity, cx);
        self.answer.begin();
        cx.notify();

        match tab {
            0 => {
                let task = entity_service::detail(cx, client, project_id, symbol);
                request::spawn_into(cx, task, |this, outcome, cx| {
                    this.finish(outcome.map(EntityAnswer::Detail), cx);
                    cx.notify();
                });
            }
            1 => {
                let filter = self.filter(cx);
                let task = entity_service::calls(cx, client, project_id, symbol, limit, filter);
                request::spawn_into(cx, task, |this, outcome, cx| {
                    this.finish(outcome.map(EntityAnswer::Calls), cx);
                    cx.notify();
                });
            }
            2 => {
                let filter = self.filter(cx);
                let task = entity_service::callers(cx, client, project_id, symbol, limit, filter);
                request::spawn_into(cx, task, |this, outcome, cx| {
                    this.finish(outcome.map(EntityAnswer::Callers), cx);
                    cx.notify();
                });
            }
            3 => {
                let task = entity_service::chain(
                    cx,
                    client,
                    project_id,
                    entity_service::ChainRequest {
                        function_id: symbol,
                        direction,
                        max_depth: depth,
                        limit,
                        filter: self.filter(cx),
                    },
                );
                request::spawn_into(cx, task, |this, outcome, cx| {
                    this.finish(outcome.map(EntityAnswer::Chain), cx);
                    cx.notify();
                });
            }
            4 => {
                let Some(target_id) = target.filter(|value| !value.is_empty()) else {
                    self.fail("entity.targetRequired", cx);
                    return;
                };
                let task =
                    entity_service::call_path(cx, client, project_id, symbol, target_id, depth);
                request::spawn_into(cx, task, |this, outcome, cx| {
                    this.finish(outcome.map(EntityAnswer::Path), cx);
                    cx.notify();
                });
            }
            5 => {
                let task = entity_service::inheritance(cx, client, project_id, symbol.clone());
                request::spawn_into(cx, task, |this, outcome, cx| {
                    this.finish(outcome.map(EntityAnswer::Inheritance), cx);
                    cx.notify();
                });
            }
            6 => {
                let task = entity_service::implementations(cx, client, project_id, symbol.clone());
                request::spawn_into(cx, task, |this, outcome, cx| {
                    this.finish(outcome.map(EntityAnswer::Implementations), cx);
                    cx.notify();
                });
            }
            _ => {
                let task = entity_service::classification_stats(cx, client, project_id);
                request::spawn_into(cx, task, |this, outcome, cx| {
                    this.finish(outcome.map(EntityAnswer::Classification), cx);
                    cx.notify();
                });
            }
        }
    }

    /// Load the typed detail rows for the selected classification.
    ///
    /// The limit is shared with the other relation tabs: one input controls
    /// how much data the panel holds, whichever query produced it.
    pub(crate) fn load_detail(&mut self, cx: &mut Context<Self>) {
        let Some(client) = ClientStore::client(cx) else {
            self.detail = Load::Failed(request::Failure::disconnected());
            cx.notify();
            return;
        };
        let Some(project_id) = AppState::global(cx).read(cx).active_project_id() else {
            self.detail = Load::Failed(request::Failure {
                key: "error.noProject",
                detail: SharedString::default(),
                candidates: Vec::new(),
                ..Default::default()
            });
            cx.notify();
            return;
        };
        let classification = self.category.read(cx).value().trim().to_ascii_lowercase();
        if !matches!(
            classification.as_str(),
            "stdlib" | "external" | "dev" | "local" | "unknown"
        ) {
            self.detail = Load::Failed(request::Failure {
                key: "entity.categoryInvalid",
                detail: SharedString::default(),
                candidates: Vec::new(),
                ..Default::default()
            });
            cx.notify();
            return;
        }
        let limit = self.number(&self.limit, 100, cx);
        self.detail.begin();
        cx.notify();
        let task =
            entity_service::classification_relations(cx, client, project_id, classification, limit);
        request::spawn_into(cx, task, |this, outcome, cx| {
            this.detail = match outcome {
                Ok(rows) => Load::Ready(rows),
                Err(error) => Load::Failed(request::Failure::from_error(&error)),
            };
            cx.notify();
        });
    }

    pub(crate) fn fail(&mut self, key: &'static str, cx: &mut Context<Self>) {
        self.answer = Load::Failed(request::Failure {
            key,
            detail: SharedString::default(),
            candidates: Vec::new(),
            ..Default::default()
        });
        cx.notify();
    }
}
