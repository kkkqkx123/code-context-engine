//! Panel render entry.

use super::*;

impl Render for ToolsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let locale = locale(cx);

        let tabs = choice_row(
            "tools-tab",
            &TOOL_TABS,
            self.tab,
            |this: &mut Self, index| {
                this.tab = index;
                this.answer = Load::idle();
            },
            cx,
        );

        let inputs = match self.tab {
            8 => v_flex()
                .gap_2()
                .child(field(
                    t("tools.paths", locale),
                    Textarea::new(&self.paths),
                    cx,
                ))
                .child(hint(t("tools.pathsHint", locale), cx))
                .into_any_element(),
            0 | 2 | 7 => v_flex()
                .gap_3()
                .child(field(
                    t("tools.code", locale),
                    Textarea::new(&self.code),
                    cx,
                ))
                .child(
                    h_flex()
                        .gap_3()
                        .items_end()
                        .child(field(
                            t("tools.language", locale),
                            Input::new(&self.language),
                            cx,
                        ))
                        .child(
                            Button::new("tools-include-ast")
                                .small()
                                .label(t("tools.includeAst", locale))
                                .selected(self.include_ast)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.include_ast = !this.include_ast;
                                    cx.notify();
                                })),
                        ),
                )
                .children(if self.tab == 7 {
                    Some(hint(t("tools.batchHint", locale), cx))
                } else {
                    None
                })
                .into_any_element(),
            1 => field(t("tools.file", locale), Input::new(&self.file), cx).into_any_element(),
            3 => v_flex()
                .gap_3()
                .child(field(t("tools.query", locale), Input::new(&self.query), cx))
                .child(
                    h_flex()
                        .gap_3()
                        .items_end()
                        .child(field(t("tools.topN", locale), Input::new(&self.top_n), cx))
                        .child(
                            Button::new("tools-all-terms")
                                .small()
                                .label(t("tools.allTerms", locale))
                                .selected(self.all_terms)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.all_terms = !this.all_terms;
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element(),
            4 => field(t("tools.files", locale), Input::new(&self.file), cx).into_any_element(),
            _ => v_flex()
                .gap_3()
                .child(field(t("tools.file", locale), Input::new(&self.file), cx))
                .child(
                    h_flex()
                        .gap_3()
                        .items_end()
                        .child(field(t("tools.line", locale), Input::new(&self.line), cx))
                        .child(field(
                            t("tools.symbol", locale),
                            Input::new(&self.symbol),
                            cx,
                        )),
                )
                .into_any_element(),
        };

        let form = field_group(cx).child(tabs).child(inputs).child(
            h_flex().gap_3().items_center().child(
                Button::new("tools-run")
                    .small()
                    .primary()
                    .label(t("common.run", locale))
                    .loading(self.answer.is_loading())
                    .on_click(cx.listener(|this, _, _, cx| this.run(cx))),
            ),
        );

        let history_row = if self.history.is_empty() {
            None
        } else {
            let mut row = h_flex().gap_1().flex_wrap();
            for entry in self.history.iter().take(6) {
                let value = entry.clone();
                row = row.child(
                    Button::new(format!("tools-history-{entry}"))
                        .small()
                        .ghost()
                        .label(SharedString::from(entry.clone()))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.file
                                .update(cx, |state, cx| state.set_value(value.clone(), window, cx));
                            cx.notify();
                        })),
                );
            }
            Some(
                v_flex()
                    .gap_1()
                    .child(hint(t("common.recent", locale), cx))
                    .child(row),
            )
        };

        let answer = match &self.answer {
            Load::Idle => empty_state(
                t("tools.emptyTitle", locale),
                Some(SharedString::from(t("tools.emptyHint", locale))),
                None,
                cx,
            )
            .into_any_element(),
            Load::Loading => skeleton_rows(3, cx).into_any_element(),
            Load::Failed(failure) => {
                failure_block_with_panel_retry(failure, locale, cx, |this, _, cx| this.run(cx))
                    .into_any_element()
            }
            Load::Ready(answer) => self.render_answer(answer, cx),
        };

        page_body("tools")
            .child(panel_header(
                t("tools.title", locale),
                Some(SharedString::from(t("tools.subtitle", locale))),
                None,
                cx,
            ))
            .child(stack().child(form).children(history_row).child(answer))
    }
}
