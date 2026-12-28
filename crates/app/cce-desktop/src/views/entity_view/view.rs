//! Panel render entry.

use super::*;

impl Render for EntityView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let locale = locale(cx);

        let tabs = choice_row(
            "entity-tab",
            &ENTITY_TABS,
            self.tab,
            |this: &mut Self, index| {
                this.tab = index;
                this.answer = Load::idle();
            },
            cx,
        );

        let direction = h_flex()
            .gap_3()
            .items_center()
            .child(hint(t("entity.direction", locale), cx))
            .child(choice_row(
                "entity-direction",
                &DIRECTION_KEYS,
                self.direction,
                |this: &mut Self, index| this.direction = index,
                cx,
            ));

        let form = field_group(cx)
            .child(tabs)
            .child(
                h_flex()
                    .gap_3()
                    .items_end()
                    .child(field(
                        t("entity.symbol", locale),
                        Input::new(&self.symbol),
                        cx,
                    ))
                    .child(field(
                        t("entity.lookup", locale),
                        Input::new(&self.lookup),
                        cx,
                    ))
                    .child(
                        Button::new("entity-lookup")
                            .small()
                            .label(t("entity.find", locale))
                            .on_click(cx.listener(|this, _, _, cx| this.lookup_symbol(cx))),
                    ),
            )
            .child(if self.tab == 4 {
                field(t("entity.target", locale), Input::new(&self.target), cx).into_any_element()
            } else {
                div().into_any_element()
            })
            .child(if self.tab == 7 {
                h_flex()
                    .gap_3()
                    .items_end()
                    .child(field(
                        t("entity.category", locale),
                        Input::new(&self.category),
                        cx,
                    ))
                    .child(
                        Button::new("entity-category-detail")
                            .small()
                            .label(t("entity.loadDetail", locale))
                            .loading(self.detail.is_loading())
                            .on_click(cx.listener(|this, _, _, cx| this.load_detail(cx))),
                    )
                    .into_any_element()
            } else {
                div().into_any_element()
            })
            .child(if matches!(self.tab, 1..=3) {
                h_flex()
                    .gap_3()
                    .items_end()
                    .child(field(
                        t("entity.prefix", locale),
                        Input::new(&self.prefix),
                        cx,
                    ))
                    .child(field(
                        t("entity.domains", locale),
                        Input::new(&self.domains),
                        cx,
                    ))
                    .child(
                        Button::new("entity-exclude-tests")
                            .small()
                            .label(t("entity.excludeTests", locale))
                            .selected(self.exclude_tests)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.exclude_tests = !this.exclude_tests;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("entity-include-external")
                            .small()
                            .label(t("entity.includeExternal", locale))
                            .selected(self.include_external)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.include_external = !this.include_external;
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            } else {
                div().into_any_element()
            })
            .child(
                h_flex()
                    .gap_3()
                    .items_end()
                    .child(field(
                        t("entity.depth", locale),
                        Input::new(&self.depth),
                        cx,
                    ))
                    .child(field(
                        t("entity.limit", locale),
                        Input::new(&self.limit),
                        cx,
                    ))
                    .child(direction)
                    .child(
                        Button::new("entity-run")
                            .small()
                            .primary()
                            .label(t("common.run", locale))
                            .loading(self.answer.is_loading())
                            .on_click(cx.listener(|this, _, _, cx| this.run(cx))),
                    )
                    .child(
                        Button::new("entity-to-graph")
                            .small()
                            .ghost()
                            .label(t("entity.openInGraph", locale))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let symbol = this.symbol.read(cx).value().trim().to_string();
                                if symbol.is_empty() {
                                    return;
                                }
                                AppState::global(cx).update(cx, |state, cx| {
                                    state.navigate(
                                        Target::GraphSeed {
                                            entity_id: SharedString::from(symbol.clone()),
                                            label: SharedString::from(symbol),
                                        },
                                        cx,
                                    );
                                });
                            })),
                    ),
            );

        let matches_block = match &self.matches {
            Load::Idle => None,
            Load::Loading => Some(skeleton_rows(3, cx).into_any_element()),
            Load::Failed(failure) => Some(
                failure_block_with_panel_retry(failure, locale, cx, |this, _, cx| {
                    this.lookup_symbol(cx)
                })
                .into_any_element(),
            ),
            Load::Ready(_) => self.render_matches(cx),
        };

        let history_row = if self.history.is_empty() {
            None
        } else {
            let mut row = h_flex().gap_1().flex_wrap();
            for entry in self.history.iter().take(6) {
                let value = entry.clone();
                row = row.child(
                    Button::new(format!("entity-history-{entry}"))
                        .small()
                        .ghost()
                        .label(SharedString::from(entry.clone()))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.symbol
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
                t("entity.emptyTitle", locale),
                Some(SharedString::from(t("entity.emptyHint", locale))),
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

        let epoch_row = {
            let current = AppState::global(cx).read(cx).epoch();
            stale_epoch(self.served_epoch, current, locale, cx).map(|banner| {
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(banner.flex_1())
                    .child(
                        Button::new("entity-replay")
                            .small()
                            .label(t("common.replay", locale))
                            .on_click(cx.listener(|this, _, _, cx| this.replay(cx))),
                    )
                    .into_any_element()
            })
        };

        page_body("entity")
            .child(panel_header(
                t("entity.title", locale),
                Some(SharedString::from(t("entity.subtitle", locale))),
                None,
                cx,
            ))
            .child(
                stack()
                    .child(form)
                    .children(matches_block)
                    .children(history_row)
                    .children(epoch_row)
                    .child(answer),
            )
    }
}
