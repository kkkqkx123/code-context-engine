//! Panel actions.

use super::*;

impl ToolsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let locale = crate::i18n::locale(cx);
        let code = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(10)
                .placeholder(t("tools.codePlaceholder", locale))
        });
        let language = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t("tools.languagePlaceholder", locale))
        });
        let file = cx
            .new(|cx| InputState::new(window, cx).placeholder(t("tools.filePlaceholder", locale)));
        let line = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t("tools.linePlaceholder", locale))
                .default_value("1")
        });
        let symbol = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t("tools.symbolPlaceholder", locale))
        });
        let query = cx
            .new(|cx| InputState::new(window, cx).placeholder(t("tools.queryPlaceholder", locale)));
        let top_n = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t("tools.topNPlaceholder", locale))
                .default_value("20")
        });
        let paths = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(4)
                .placeholder(t("tools.pathsPlaceholder", locale))
        });
        let history = history::entries(HistoryKind::Tools, cx);
        Self {
            code,
            language,
            file,
            line,
            symbol,
            query,
            top_n,
            paths,
            tab: 0,
            include_ast: false,
            all_terms: false,
            answer: Load::idle(),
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

    pub(crate) fn run(&mut self, cx: &mut Context<Self>) {
        let Some(client) = ClientStore::client(cx) else {
            self.answer = Load::Failed(request::Failure::disconnected());
            cx.notify();
            return;
        };
        let tab = self.tab;
        let code = self.code.read(cx).value().to_string();
        let language = crate::services::optional_text(&self.language.read(cx).value());
        let file = self.file.read(cx).value().trim().to_string();
        let symbol = crate::services::optional_text(&self.symbol.read(cx).value());
        let query = self.query.read(cx).value().trim().to_string();
        let include_ast = self.include_ast;
        let all_terms = self.all_terms;
        let top_n = self.number(&self.top_n, 20, cx);
        let line_text = self.line.read(cx).value().to_string();

        // Snippet tools need text, file tools need a path, and both navigation
        // tools need a usable line number.
        if matches!(tab, 0 | 2 | 7) && code.trim().is_empty() {
            self.fail("tools.codeRequired", cx);
            return;
        }
        if tab == 7 && tools_service::batch_items(&code, language.clone()).is_empty() {
            self.fail("tools.codeRequired", cx);
            return;
        }
        if tab == 8 && crate::services::split_list(&self.paths.read(cx).value()).is_empty() {
            self.fail("tools.pathsRequired", cx);
            return;
        }
        if matches!(tab, 1 | 4 | 5 | 6) && file.is_empty() {
            self.fail("tools.fileRequired", cx);
            return;
        }
        if tab == 3 && query.is_empty() {
            self.fail("tools.queryRequired", cx);
            return;
        }

        let line = if matches!(tab, 5 | 6) {
            match tools_service::parse_line(&line_text) {
                Ok(line) => line,
                Err(_) => {
                    self.fail("tools.lineRequired", cx);
                    return;
                }
            }
        } else {
            0
        };

        match tab {
            0 => history::push(
                HistoryKind::Tools,
                &code.chars().take(80).collect::<String>(),
                cx,
            ),
            1 => history::push(HistoryKind::Tools, &file, cx),
            3 => history::push(HistoryKind::Tools, &query, cx),
            _ => {}
        }
        self.history = history::entries(HistoryKind::Tools, cx);

        // Project-scoped tools need a scope; snippet tools do not.
        let project_id = if matches!(tab, 1 | 3..=6 | 8) {
            match AppState::global(cx).read(cx).active_project_id() {
                Some(id) => Some(id),
                None => {
                    self.fail("error.noProject", cx);
                    return;
                }
            }
        } else {
            None
        };

        self.answer.begin();
        cx.notify();

        match tab {
            0 => {
                let task = tools_service::fold(cx, client, code, language);
                request::spawn_into(cx, task, |this, outcome, cx| {
                    this.answer = match outcome {
                        Ok(value) => Load::Ready(ToolAnswer::Fold(value)),
                        Err(error) => Load::Failed(request::Failure::from_error(&error)),
                    };
                    cx.notify();
                });
            }
            1 => {
                let project_id = project_id.unwrap_or_default();
                let task = tools_service::compress(cx, client, project_id, file, false);
                request::spawn_into(cx, task, |this, outcome, cx| {
                    this.answer = match outcome {
                        Ok(value) => Load::Ready(ToolAnswer::Compress(value)),
                        Err(error) => Load::Failed(request::Failure::from_error(&error)),
                    };
                    cx.notify();
                });
            }
            7 => {
                let task = tools_service::fold_batch(cx, client, code, language);
                request::spawn_into(cx, task, |this, outcome, cx| {
                    this.answer = match outcome {
                        Ok(value) => Load::Ready(ToolAnswer::FoldBatch(value)),
                        Err(error) => Load::Failed(request::Failure::from_error(&error)),
                    };
                    cx.notify();
                });
            }
            8 => {
                let paths = crate::services::split_list(&self.paths.read(cx).value());
                let project_id = project_id.unwrap_or_default();
                let task = tools_service::compress_batch(cx, client, project_id, paths);
                request::spawn_into(cx, task, |this, outcome, cx| {
                    this.answer = match outcome {
                        Ok(value) => Load::Ready(ToolAnswer::CompressBatch(value)),
                        Err(error) => Load::Failed(request::Failure::from_error(&error)),
                    };
                    cx.notify();
                });
            }
            2 => {
                let task = tools_service::diagnose(cx, client, code, language, include_ast);
                request::spawn_into(cx, task, |this, outcome, cx| {
                    this.answer = match outcome {
                        Ok(value) => Load::Ready(ToolAnswer::Diagnose(value)),
                        Err(error) => Load::Failed(request::Failure::from_error(&error)),
                    };
                    cx.notify();
                });
            }
            3 => {
                let project_id = project_id.unwrap_or_default();
                let task = tools_service::keyword(cx, client, project_id, query, top_n, all_terms);
                request::spawn_into(cx, task, |this, outcome, cx| {
                    this.answer = match outcome {
                        Ok(value) => Load::Ready(ToolAnswer::Keyword(value)),
                        Err(error) => Load::Failed(request::Failure::from_error(&error)),
                    };
                    cx.notify();
                });
            }
            4 => {
                let project_id = project_id.unwrap_or_default();
                let paths = crate::services::split_list(&file);
                let task = tools_service::symbols(cx, client, project_id, paths);
                request::spawn_into(cx, task, |this, outcome, cx| {
                    this.answer = match outcome {
                        Ok(value) => Load::Ready(ToolAnswer::Symbols(value)),
                        Err(error) => Load::Failed(request::Failure::from_error(&error)),
                    };
                    cx.notify();
                });
            }
            5 => {
                let project_id = project_id.unwrap_or_default();
                let task = tools_service::references(cx, client, project_id, file, line, symbol);
                request::spawn_into(cx, task, |this, outcome, cx| {
                    this.answer = match outcome {
                        Ok(value) => Load::Ready(ToolAnswer::References(value)),
                        Err(error) => Load::Failed(request::Failure::from_error(&error)),
                    };
                    cx.notify();
                });
            }
            _ => {
                let project_id = project_id.unwrap_or_default();
                let task = tools_service::definition(cx, client, project_id, file, line, symbol);
                request::spawn_into(cx, task, |this, outcome, cx| {
                    this.answer = match outcome {
                        Ok(value) => Load::Ready(ToolAnswer::Definition(value)),
                        Err(error) => Load::Failed(request::Failure::from_error(&error)),
                    };
                    cx.notify();
                });
            }
        }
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

    pub(crate) fn mono_block(&self, text: String, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme().colors;
        div()
            .w_full()
            .p_3()
            .rounded(px(CARD_RADIUS))
            .border_1()
            .border_color(theme.border)
            .font_family(cx.theme().mono_font_family.clone())
            .text_xs()
            .child(SharedString::from(text))
            .into_any_element()
    }
}
