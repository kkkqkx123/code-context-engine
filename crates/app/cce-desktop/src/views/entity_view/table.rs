//! Call-chain table columns and rows.

use super::*;

pub(crate) fn call_columns(locale: crate::settings::Locale) -> [Column; 4] {
    [
        Column::grow(t("entity.colName", locale)),
        Column::fixed(t("entity.colDepth", locale), 70.0),
        Column::fixed(t("entity.colRelation", locale), 140.0),
        Column::grow(t("entity.colFile", locale)),
    ]
}

pub(crate) fn call_row(node: &cce_api::models::CallChainNode) -> Vec<Cell> {
    vec![
        Cell::new(SharedString::from(node.function_name.clone())),
        Cell::muted(SharedString::from(node.depth.to_string())),
        Cell::toned(SharedString::from(node.relation_type.clone()), Tone::Info),
        Cell::muted(SharedString::from(
            node.file_path.clone().unwrap_or_else(|| "-".to_string()),
        )),
    ]
}
