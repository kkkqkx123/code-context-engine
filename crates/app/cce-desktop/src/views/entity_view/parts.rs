//! Panel render fragments.

use super::*;

impl EntityView {
    pub(crate) fn render_matches(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let response = self.matches.ready()?;
        if response.items.is_empty() {
            return None;
        }
        let locale = locale(cx);
        let mut list = v_flex().gap_1().w_full();
        for item in response.items.iter().take(10) {
            let id = item.stable_id.clone().unwrap_or_default();
            list = list.child(
                Button::new(format!("entity-match-{id}"))
                    .small()
                    .ghost()
                    .label(SharedString::from(format!(
                        "{} · {} · {}",
                        item.name,
                        item.kind,
                        item.file_path.clone().unwrap_or_default()
                    )))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.use_match(id.clone(), window, cx)
                    })),
            );
        }
        Some(
            v_flex()
                .gap_1()
                .child(hint(t("entity.matches", locale), cx))
                .child(list)
                .into_any_element(),
        )
    }

    pub(crate) fn render_answer(
        &self,
        answer: &EntityAnswer,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let locale = locale(cx);
        match answer {
            EntityAnswer::Detail(response) => {
                let function = &response.function;
                let mut block = surface(cx)
                    .child(
                        div()
                            .text_sm()
                            .child(SharedString::from(function.signature.clone())),
                    )
                    .child(hint(
                        SharedString::from(format!(
                            "{} · {}:{}-{}",
                            function.id, function.file_path, function.start_line, function.end_line
                        )),
                        cx,
                    ));
                if let Some(doc) = &function.doc_comment {
                    block = block.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(SharedString::from(doc.clone())),
                    );
                }
                block.into_any_element()
            }
            EntityAnswer::Calls(response) => {
                let columns = call_columns(locale);
                let rows: Vec<Vec<Cell>> = response.callees.iter().map(call_row).collect();
                self.block(
                    &columns,
                    &rows,
                    format!(
                        "{} {}",
                        response.page.total.unwrap_or(response.callees.len()),
                        t("entity.callees", locale)
                    ),
                    cx,
                )
            }
            EntityAnswer::Callers(response) => {
                let columns = call_columns(locale);
                let rows: Vec<Vec<Cell>> = response.callers.iter().map(call_row).collect();
                self.block(
                    &columns,
                    &rows,
                    format!(
                        "{} {}",
                        response.page.total.unwrap_or(response.callers.len()),
                        t("entity.callers", locale)
                    ),
                    cx,
                )
            }
            EntityAnswer::Chain(response) => {
                let columns = call_columns(locale);
                let rows: Vec<Vec<Cell>> = response.call_chain.iter().map(call_row).collect();
                self.block(
                    &columns,
                    &rows,
                    format!(
                        "{} · epoch {}",
                        response.direction, response.relation.relation_epoch
                    ),
                    cx,
                )
            }
            EntityAnswer::Path(response) => {
                if !response.path_found {
                    return empty_state(
                        t("entity.noPath", locale),
                        Some(SharedString::from(format!(
                            "epoch {}",
                            response.relation.relation_epoch
                        ))),
                        None,
                        cx,
                    )
                    .into_any_element();
                }
                let columns = call_columns(locale);
                let rows: Vec<Vec<Cell>> = response.path.iter().map(call_row).collect();
                self.block(
                    &columns,
                    &rows,
                    format!("{} {}", response.path_length, t("entity.hops", locale)),
                    cx,
                )
            }
            EntityAnswer::Inheritance(response) => {
                let columns = [
                    Column::grow(t("entity.colClass", locale)),
                    Column::fixed(t("entity.colRelation", locale), 120.0),
                    Column::grow(t("entity.colFile", locale)),
                ];
                let mut rows: Vec<Vec<Cell>> = Vec::new();
                for base in &response.base_classes {
                    rows.push(vec![
                        Cell::new(SharedString::from(base.class_name.clone())),
                        Cell::toned(SharedString::from("base"), Tone::Info),
                        Cell::muted(SharedString::from(base.file_path.clone())),
                    ]);
                }
                for derived in &response.derived_classes {
                    rows.push(vec![
                        Cell::new(SharedString::from(derived.class_name.clone())),
                        Cell::toned(SharedString::from("derived"), Tone::Success),
                        Cell::muted(SharedString::from(derived.file_path.clone())),
                    ]);
                }
                self.block(&columns, &rows, response.class_name.clone(), cx)
            }
            EntityAnswer::Implementations(response) => {
                let columns = [
                    Column::grow(t("entity.colClass", locale)),
                    Column::fixed(t("entity.colRelation", locale), 120.0),
                    Column::grow(t("entity.colFile", locale)),
                ];
                let mut rows: Vec<Vec<Cell>> = Vec::new();
                for interface in &response.implemented_interfaces {
                    rows.push(vec![
                        Cell::new(SharedString::from(interface.interface_name.clone())),
                        Cell::toned(SharedString::from("implements"), Tone::Info),
                        Cell::muted(SharedString::from(interface.file_path.clone())),
                    ]);
                }
                for class in &response.implementing_classes {
                    rows.push(vec![
                        Cell::new(SharedString::from(class.class_name.clone())),
                        Cell::toned(SharedString::from("implemented-by"), Tone::Success),
                        Cell::muted(SharedString::from(class.file_path.clone())),
                    ]);
                }
                self.block(&columns, &rows, response.class_name.clone(), cx)
            }
            EntityAnswer::Classification(response) => {
                let columns = [
                    Column::grow(t("entity.colClassification", locale)),
                    Column::fixed(t("entity.colCount", locale), 90.0),
                ];
                let mut entries: Vec<(&String, &usize)> = response.stats.iter().collect();
                entries.sort_by(|left, right| right.1.cmp(left.1));
                let rows: Vec<Vec<Cell>> = entries
                    .into_iter()
                    .map(|(name, count)| {
                        vec![
                            Cell::new(SharedString::from(name.clone())),
                            Cell::muted(SharedString::from(count.to_string())),
                        ]
                    })
                    .collect();
                let stats = self.block(
                    &columns,
                    &rows,
                    format!("{} {}", response.total, t("entity.relations", locale)),
                    cx,
                );
                let detail_columns = [
                    Column::grow(t("entity.colCaller", locale)),
                    Column::grow(t("entity.colCallee", locale)),
                    Column::fixed(t("entity.colRelation", locale), 140.0),
                    Column::fixed(t("entity.colTarget", locale), 160.0),
                    Column::fixed(t("entity.colCallSite", locale), 180.0),
                ];
                let detail = match &self.detail {
                    Load::Idle => div().into_any_element(),
                    Load::Loading => skeleton_rows(3, cx).into_any_element(),
                    Load::Failed(failure) => {
                        failure_block_with_panel_retry(failure, locale, cx, |this, _, cx| {
                            this.load_detail(cx)
                        })
                        .into_any_element()
                    }
                    Load::Ready(response) => {
                        let rows: Vec<Vec<Cell>> = response
                            .relations
                            .iter()
                            .map(|row| {
                                vec![
                                    Cell::new(SharedString::from(format!(
                                        "{} ({})",
                                        row.caller_name, row.caller_stable_id
                                    ))),
                                    Cell::new(SharedString::from(row.callee_name.clone())),
                                    Cell::toned(
                                        SharedString::from(row.relation_type.clone()),
                                        Tone::Info,
                                    ),
                                    Cell::muted(SharedString::from(
                                        row.external_target.clone().unwrap_or_default(),
                                    )),
                                    Cell::muted(SharedString::from(format!(
                                        "{}:{}",
                                        row.caller_file_path, row.call_line
                                    ))),
                                ]
                            })
                            .collect();
                        self.block(
                            &detail_columns,
                            &rows,
                            format!("{} {}", rows.len(), t("entity.detailRows", locale)),
                            cx,
                        )
                    }
                };
                v_flex()
                    .gap_3()
                    .w_full()
                    .child(stats)
                    .child(detail)
                    .into_any_element()
            }
        }
    }

    pub(crate) fn block(
        &self,
        columns: &[Column],
        rows: &[Vec<Cell>],
        summary: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let locale = locale(cx);
        if rows.is_empty() {
            return empty_state(t("entity.noRows", locale), Some(summary.into()), None, cx)
                .into_any_element();
        }
        surface(cx)
            .child(hint(SharedString::from(summary), cx))
            .child(data_grid(PanelKind::Entities, columns, rows, &mut *cx))
            .into_any_element()
    }
}
