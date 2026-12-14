//! Summary view formatting.

use super::*;
use std::collections::HashMap;

use crate::aggregator::EntityNlDocument;

pub fn metadata_from_summary_view(
    summary: &super::super::summary_view::ExportSummaryView,
) -> FileExportMetadata {
    let labels = format_summary_entity_labels(&summary.main_entities, &HashMap::new());
    let mut parts = Vec::new();

    if !summary.summary_text.is_empty() {
        parts.push(summary.summary_text.clone());
    }

    if !labels.is_empty() {
        parts.push(format!("entities: {}", labels.join(", ")));
    }

    if summary.line_count > 0 {
        parts.push(format!("{} lines", summary.line_count));
    }

    FileExportMetadata {
        file_doc_comment: summary.file_doc_comment.clone(),
        imports: summary.imports.clone(),
        exports: summary.exports.clone(),
        summary_line: if parts.is_empty() {
            None
        } else {
            Some(format!("summary: {}", parts.join(" | ")))
        },
    }
}

/// Build labeled entity strings for summary metadata.
///
/// When `entity_lookup` is empty, entities render as bare names.
pub fn format_summary_entity_labels(
    main_entities: &[String],
    entity_lookup: &HashMap<&str, &EntityNlDocument>,
) -> Vec<String> {
    main_entities
        .iter()
        .map(|name| {
            if let Some(entity) = entity_lookup.get(name.as_str()) {
                format!(
                    "`{}{} {}`",
                    MarkdownFormatter::format_modifiers(&entity.modifiers),
                    kind_label_lowercase(entity.kind),
                    entity.name
                )
            } else if looks_like_type_parameter(name) {
                format!("`type parameter {}`", name)
            } else {
                format!("`{}`", name)
            }
        })
        .collect()
}
