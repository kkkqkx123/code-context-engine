//! Panel render entry.

use super::*;

impl Render for GraphView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let locale = locale(cx);

        let tabs = choice_row(
            "graph-tab",
            &TABS,
            self.tab,
            |this: &mut Self, index| {
                this.tab = index;
                this.result = Load::idle();
            },
            cx,
        );

        let direction = h_flex()
            .gap_3()
            .items_center()
            .child(hint(t("graph.direction", locale), cx))
            .child(choice_row(
                "graph-direction",
                &DIRECTION_KEYS,
                self.direction,
                |this: &mut Self, index| this.direction = index,
                cx,
            ));

        let form = field_group(cx)
            .child(tabs)
            .child(field(t("graph.seed", locale), Input::new(&self.seed), cx))
            .child(self.render_secondary_inputs(cx))
            .child(
                h_flex()
                    .gap_3()
                    .items_end()
                    .child(field(t("graph.depth", locale), Input::new(&self.depth), cx))
                    .child(field(t("graph.limit", locale), Input::new(&self.limit), cx))
                    .child(direction)
                    .child(
                        Button::new("graph-run")
                            .small()
                            .primary()
                            .label(t("common.run", locale))
                            .loading(self.result.is_loading())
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
                    Button::new(format!("graph-history-{entry}"))
                        .small()
                        .ghost()
                        .label(SharedString::from(entry.clone()))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.seed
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

        let answer = match &self.result {
            Load::Idle => empty_state(
                t("graph.emptyTitle", locale),
                Some(SharedString::from(t("graph.emptyHint", locale))),
                None,
                cx,
            )
            .into_any_element(),
            Load::Loading => skeleton_rows(3, cx).into_any_element(),
            Load::Failed(failure) => {
                failure_block_with_panel_retry(failure, locale, cx, |this, _, cx| this.run(cx))
                    .into_any_element()
            }
            Load::Ready(answer) if self.presentation == 1 => self.render_canvas_panel(answer, cx),
            Load::Ready(answer) => self.render_answer(answer, cx),
        };

        page_body("graph")
            .child(panel_header(
                t("graph.title", locale),
                Some(SharedString::from(t("graph.subtitle", locale))),
                None,
                cx,
            ))
            .child(
                stack()
                    .child(form)
                    .children(history_row)
                    .child(self.render_epoch_row(locale, cx))
                    .child(self.render_presentation_row(cx))
                    .children(if self.presentation == 1 {
                        Some(self.render_filter_row(cx))
                    } else {
                        None
                    })
                    .child(answer),
            )
    }
}
