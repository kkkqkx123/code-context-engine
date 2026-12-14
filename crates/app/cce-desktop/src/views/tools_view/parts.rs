//! Panel render fragments.

use super::*;

impl ToolsView {
    pub(crate) fn render_answer(&self, answer: &ToolAnswer, cx: &mut Context<Self>) -> AnyElement {
        let locale = locale(cx);
        let dense = AppState::global(cx).read(cx).density.is_dense();
        match answer {
            ToolAnswer::Fold(response) => v_flex()
                .gap_2()
                .w_full()
                .child(hint(
                    SharedString::from(format!(
                        "{} · {} → {} tokens · {}",
                        response.language,
                        response.original_tokens,
                        response.folded_tokens,
                        response.structure_known
                    )),
                    cx,
                ))
                .child(self.mono_block(response.folded_text.clone(), cx))
                .into_any_element(),
            ToolAnswer::FoldBatch(response) => {
                let columns = [
                    Column::grow(t("tools.colItem", locale)),
                    Column::fixed(t("tools.colTokens", locale), 130.0),
                    Column::fixed(t("tools.colStructure", locale), 110.0),
                ];
                let rows: Vec<Vec<Cell>> = response
                    .results
                    .iter()
                    .map(|item| {
                        vec![
                            Cell::new(SharedString::from(item.id.clone())),
                            Cell::muted(SharedString::from(format!(
                                "{} -> {}",
                                item.original_tokens, item.folded_tokens
                            ))),
                            Cell::muted(SharedString::from(if item.structure_known {
                                "known".to_string()
                            } else {
                                "unknown".to_string()
                            })),
                        ]
                    })
                    .collect();
                surface(dense, cx)
                    .child(hint(
                        SharedString::from(format!(
                            "{} -> {} tokens",
                            response.stats.total_original_tokens,
                            response.stats.total_folded_tokens
                        )),
                        cx,
                    ))
                    .child(data_grid(
                        PanelKind::Tools,
                        &columns,
                        &rows,
                        dense,
                        &mut *cx,
                    ))
                    .into_any_element()
            }
            ToolAnswer::CompressBatch(response) => {
                let mut rows: Vec<Vec<Cell>> = response
                    .successes
                    .iter()
                    .map(|entry| {
                        vec![
                            Cell::new(SharedString::from(entry.path.clone())),
                            Cell::toned(SharedString::from("ok"), Tone::Success),
                            Cell::muted(SharedString::from(format!(
                                "{} chars",
                                entry.result.semantic_text.chars().count()
                            ))),
                        ]
                    })
                    .collect();
                for failure in &response.failures {
                    rows.push(vec![
                        Cell::new(SharedString::from(failure.path.clone())),
                        Cell::toned(SharedString::from("failed"), Tone::Danger),
                        Cell::muted(SharedString::from(failure.error.clone())),
                    ]);
                }
                let columns = [
                    Column::grow(t("tools.colFile", locale)),
                    Column::fixed(t("tools.colOutcome", locale), 90.0),
                    Column::grow(t("tools.colDetail", locale)),
                ];
                surface(dense, cx)
                    .child(data_grid(
                        PanelKind::Tools,
                        &columns,
                        &rows,
                        dense,
                        &mut *cx,
                    ))
                    .into_any_element()
            }
            ToolAnswer::Compress(response) => {
                let Some(result) = &response.result else {
                    return hint(
                        SharedString::from(response.error.clone().unwrap_or_default()),
                        cx,
                    )
                    .into_any_element();
                };
                v_flex()
                    .gap_2()
                    .w_full()
                    .child(hint(
                        SharedString::from(format!(
                            "{} · {} · cache={}",
                            result.file_path, result.language, result.from_cache
                        )),
                        cx,
                    ))
                    .child(self.mono_block(result.semantic_text.clone(), cx))
                    .into_any_element()
            }
            ToolAnswer::Diagnose(response) => {
                let Some(result) = &response.result else {
                    return hint(
                        SharedString::from(response.error.clone().unwrap_or_default()),
                        cx,
                    )
                    .into_any_element();
                };
                let columns = [
                    Column::grow(t("tools.colMessage", locale)),
                    Column::fixed(t("tools.colKind", locale), 140.0),
                    Column::fixed(t("tools.colPrecision", locale), 110.0),
                    Column::fixed(t("tools.colPosition", locale), 110.0),
                ];
                let rows: Vec<Vec<Cell>> = result
                    .diagnostics
                    .iter()
                    .map(|entry| {
                        vec![
                            Cell::new(SharedString::from(entry.message.clone())),
                            Cell::toned(SharedString::from(entry.kind.clone()), Tone::Warning),
                            Cell::muted(SharedString::from(entry.precision.clone())),
                            Cell::muted(SharedString::from(format!(
                                "{}:{}",
                                entry.position.row, entry.position.column
                            ))),
                        ]
                    })
                    .collect();
                let summary = format!(
                    "{} · valid={} · {} {}",
                    result.language,
                    result.is_valid,
                    result.diagnostics.len(),
                    t("tools.diagnostics", locale)
                );
                if rows.is_empty() {
                    return empty_state(
                        t("tools.noDiagnostics", locale),
                        Some(summary.into()),
                        None,
                        cx,
                    )
                    .into_any_element();
                }
                surface(dense, cx)
                    .child(hint(SharedString::from(summary), cx))
                    .child(data_grid(
                        PanelKind::Tools,
                        &columns,
                        &rows,
                        dense,
                        &mut *cx,
                    ))
                    .into_any_element()
            }
            ToolAnswer::Keyword(response) => {
                let Some(result) = &response.result else {
                    return hint(
                        SharedString::from(response.error.clone().unwrap_or_default()),
                        cx,
                    )
                    .into_any_element();
                };
                let columns = [
                    Column::grow(t("tools.colFile", locale)),
                    Column::fixed(t("tools.colScore", locale), 90.0),
                ];
                let rows: Vec<Vec<Cell>> = result
                    .results
                    .iter()
                    .map(|item| {
                        vec![
                            Cell::new(SharedString::from(item.file_path.clone())),
                            Cell::muted(SharedString::from(format!("{:.3}", item.score))),
                        ]
                    })
                    .collect();
                if rows.is_empty() {
                    return empty_state(t("tools.noResults", locale), None, None, cx)
                        .into_any_element();
                }
                surface(dense, cx)
                    .child(hint(
                        SharedString::from(format!("{} {}", result.total, t("tools.hits", locale))),
                        cx,
                    ))
                    .child(data_grid(
                        PanelKind::Tools,
                        &columns,
                        &rows,
                        dense,
                        &mut *cx,
                    ))
                    .into_any_element()
            }
            ToolAnswer::Symbols(response) => {
                let Some(result) = &response.result else {
                    return hint(
                        SharedString::from(response.error.clone().unwrap_or_default()),
                        cx,
                    )
                    .into_any_element();
                };
                let columns = [
                    Column::grow(t("tools.colSymbol", locale)),
                    Column::fixed(t("tools.colKind", locale), 120.0),
                    Column::fixed(t("tools.colPosition", locale), 110.0),
                ];
                let mut rows: Vec<Vec<Cell>> = Vec::new();
                for file in &result.results {
                    for symbol in file.symbols.iter().flatten() {
                        rows.push(vec![
                            Cell::new(SharedString::from(symbol.name.clone())),
                            Cell::toned(SharedString::from(symbol.kind.clone()), Tone::Info),
                            Cell::muted(SharedString::from(format!(
                                "{}:{}",
                                file.path, symbol.line
                            ))),
                        ]);
                    }
                }
                if rows.is_empty() {
                    return empty_state(t("tools.noSymbols", locale), None, None, cx)
                        .into_any_element();
                }
                surface(dense, cx)
                    .child(data_grid(
                        PanelKind::Tools,
                        &columns,
                        &rows,
                        dense,
                        &mut *cx,
                    ))
                    .into_any_element()
            }
            ToolAnswer::References(response) => {
                let Some(result) = &response.result else {
                    return hint(
                        SharedString::from(response.error.clone().unwrap_or_default()),
                        cx,
                    )
                    .into_any_element();
                };
                let columns = [
                    Column::grow(t("tools.colFile", locale)),
                    Column::fixed(t("tools.colPosition", locale), 110.0),
                    Column::fixed(t("tools.colCount", locale), 80.0),
                ];
                let rows: Vec<Vec<Cell>> = result
                    .references
                    .iter()
                    .map(|group| {
                        let first = group.references.first();
                        let position = first
                            .map(|reference| format!("{}:{}", reference.line, reference.column))
                            .unwrap_or_default();
                        vec![
                            Cell::new(SharedString::from(group.path.clone())),
                            Cell::muted(SharedString::from(position)),
                            Cell::muted(SharedString::from(group.count.to_string())),
                        ]
                    })
                    .collect();
                if rows.is_empty() {
                    return empty_state(t("tools.noReferences", locale), None, None, cx)
                        .into_any_element();
                }
                surface(dense, cx)
                    .child(hint(
                        SharedString::from(format!(
                            "{} · {} {}",
                            result.total_count,
                            result.file_count,
                            t("tools.files", locale)
                        )),
                        cx,
                    ))
                    .child(data_grid(
                        PanelKind::Tools,
                        &columns,
                        &rows,
                        dense,
                        &mut *cx,
                    ))
                    .into_any_element()
            }
            ToolAnswer::Definition(response) => {
                let Some(result) = &response.result else {
                    return hint(
                        SharedString::from(response.error.clone().unwrap_or_default()),
                        cx,
                    )
                    .into_any_element();
                };
                if result.definitions.is_empty() {
                    return empty_state(t("tools.noDefinition", locale), None, None, cx)
                        .into_any_element();
                }
                let mut block = v_flex().gap_3().w_full();
                for definition in &result.definitions {
                    block = block.child(
                        v_flex()
                            .gap_2()
                            .w_full()
                            .child(hint(
                                SharedString::from(format!(
                                    "{} · {}:{}-{}",
                                    definition.signature,
                                    definition.location.path,
                                    definition.location.line,
                                    definition.location.end_line
                                )),
                                cx,
                            ))
                            .child(self.mono_block(definition.code.clone(), cx)),
                    );
                }
                block.into_any_element()
            }
        }
    }
}
