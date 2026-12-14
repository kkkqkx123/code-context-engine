//! Formatter entry points.

use super::*;
use std::path::PathBuf;

use cce_parser::ast_to_nl::clean_comment_content;
use cce_types::entity::EntityKind;

use crate::aggregator::FileNlDocument;
use crate::direct_generator::DirectExportDocument;
use crate::error::ExportError;

impl MarkdownFormatter {
    pub fn new() -> Self {
        Self {
            project_root: PathBuf::new(),
        }
    }

    /// Create a new markdown formatter with project root
    pub fn with_project_root(project_root: PathBuf) -> Self {
        Self { project_root }
    }
}
impl MarkdownFormatter {
    pub fn format(&self, doc: &FileNlDocument) -> Result<String, ExportError> {
        let mut output = String::new();

        // Title: relative path only (language removed - implied by file extension)
        let display_path = self.make_relative(&doc.source_path);
        output.push_str(&format!("# {}\n\n", display_path));

        // File-level documentation comment (from //! crate/module doc)
        if let Some(ref summary) = doc.summary
            && let Some(ref file_doc) = summary.file_doc_comment
        {
            let cleaned_doc = clean_comment_content(file_doc);
            if !cleaned_doc.is_empty() {
                output.push_str(&cleaned_doc);
                output.push_str("\n\n");
            }
        }

        // Metadata section: imports, exports, summary
        let mut has_metadata = false;

        // Imports (compact, inline style)
        if !doc.imports.is_empty() {
            output.push_str(&format!("- imports: `{}`\n", doc.imports.join("`, `")));
            has_metadata = true;
        }

        // Exports (compact, inline style)
        if !doc.exports.is_empty() {
            output.push_str(&format!("- exports: `{}`\n", doc.exports.join("`, `")));
            has_metadata = true;
        }

        // Clean summary from FileSummary data
        if let Some(ref summary) = doc.summary
            && let Some(summary_line) = self.format_summary(summary, &doc.entities)
        {
            output.push_str(&summary_line);
            output.push('\n');
            has_metadata = true;
        }

        // Separator between metadata and entities
        if has_metadata {
            output.push_str("---\n");
        }

        // Build hierarchical entity tree from flat list
        let tree = self.build_entity_tree(&doc.entities);

        // Render tree with nested formatting and constant merging
        if !tree.is_empty() {
            for node in &tree {
                self.render_node(node, &mut output, 0);
            }
        }

        Ok(output)
    }

    /// Format a list of direct export documents as a complete file-level Markdown document.
    ///
    /// This provides a unified formatting path for the direct exporter, producing
    /// output consistent with the `format()` method for `FileNlDocument`:
    /// file-level title, metadata section, and `---` separated entity entries.
    pub fn format_file_export(
        &self,
        file_path: &str,
        exports: &[DirectExportDocument],
        metadata: &FileExportMetadata,
    ) -> Result<String, ExportError> {
        let mut output = String::new();

        // Title: relative path
        let display_path = self.make_relative(file_path);
        output.push_str(&format!("{}\n\n", display_path));

        // File-level documentation comment
        if let Some(ref file_doc) = metadata.file_doc_comment {
            let cleaned_doc = clean_comment_content(file_doc);
            if !cleaned_doc.is_empty() {
                output.push_str(&cleaned_doc);
                output.push_str("\n\n");
            }
        }

        // Metadata section
        let mut has_metadata = false;

        if !metadata.imports.is_empty() {
            output.push_str(&format!("- imports: `{}`\n", metadata.imports.join("`, `")));
            has_metadata = true;
        }

        if !metadata.exports.is_empty() {
            output.push_str(&format!("- exports: `{}`\n", metadata.exports.join("`, `")));
            has_metadata = true;
        }

        if let Some(ref summary_line) = metadata.summary_line {
            output.push_str(&format!("{}\n", summary_line));
            has_metadata = true;
        }

        if has_metadata {
            output.push_str("---\n");
        }

        // Render each export entity
        for (i, export) in exports.iter().enumerate() {
            output.push_str(&self.format_direct_export(export)?);
            if i < exports.len() - 1 {
                output.push_str("---\n\n");
            }
        }

        Ok(output)
    }

    /// Format a single DirectExportDocument entry
    pub(crate) fn format_direct_export(
        &self,
        doc: &DirectExportDocument,
    ) -> Result<String, ExportError> {
        let mut output = String::new();

        // Header: modifiers + kind + name
        let mut kind_str = format!("{}", doc.kind);
        if !doc.modifiers.is_empty() {
            kind_str = format!("{} {}", doc.modifiers.join(" "), kind_str);
        }
        output.push_str(&format!("{} {}\n", kind_str, doc.name));

        // Doc comment
        if let Some(comment) = &doc.doc_comment {
            let cleaned =
                super::super::direct_generator::DirectExportGenerator::clean_doc_comment_preserving_lines(
                    comment,
                );
            if !cleaned.is_empty() {
                output.push('\n');
                output.push_str(&cleaned);
            }
        }

        // NL description
        if let Some(embedding_text) = &doc.embedding_text {
            let cleaned = super::super::path_utils::strip_index_context(embedding_text);
            if !cleaned.is_empty() {
                output.push_str("\n\n");
                output.push_str(&cleaned);
            }
        }

        // Members
        if !doc.members.is_empty() {
            output.push_str("\n\nMembers:\n");
            for member in &doc.members {
                let line_range = if member.start_line == member.end_line {
                    format!("line {}", member.start_line)
                } else {
                    format!("lines {}-{}", member.start_line, member.end_line)
                };
                output.push_str(&format!(
                    "  {} {}: {}\n",
                    member.kind, member.name, line_range
                ));
                if let Some(doc_comment) = &member.doc_comment {
                    let cleaned =
                        super::super::direct_generator::DirectExportGenerator::clean_doc_comment(
                            doc_comment,
                        );
                    if !cleaned.is_empty() {
                        output.push_str(&format!("    {}\n", cleaned));
                    }
                }
                if let Some(embedding_text) = &member.embedding_text {
                    let cleaned = super::super::path_utils::strip_index_context(embedding_text);
                    if !cleaned.is_empty() {
                        for line in cleaned.lines() {
                            output.push_str(&format!("    {}\n", line));
                        }
                    }
                }
            }
        }

        // Nested items
        if !doc.nested_items.is_empty() {
            output.push_str("\nNested Items:\n");
            for nested in &doc.nested_items {
                let line_range = if nested.start_line == nested.end_line {
                    format!("line {}", nested.start_line)
                } else {
                    format!("lines {}-{}", nested.start_line, nested.end_line)
                };
                output.push_str(&format!(
                    "  {} {}: {}\n",
                    nested.group_type, nested.name, line_range
                ));
            }
        }

        // Related entities (relation enhancement)
        if !doc.related_entities.is_empty() {
            output.push_str("\nrelated: ");
            output.push_str(&self.format_related(&doc.related_entities));
            output.push('\n');
        }

        output.push('\n');
        Ok(output)
    }
}
impl Default for MarkdownFormatter {
    fn default() -> Self {
        Self::new()
    }
}

/// Lowercase entity kind label for inline descriptions
///
/// Used in compact container descriptions like "struct OnceCell (line 8-13)".
pub(crate) fn kind_label_lowercase(kind: EntityKind) -> &'static str {
    match kind {
        EntityKind::Function => "function",
        EntityKind::Method => "method",
        EntityKind::Accessor => "accessor",
        EntityKind::Class => "class",
        EntityKind::Struct => "struct",
        EntityKind::Enum => "enum",
        EntityKind::Interface => "interface",
        EntityKind::Trait => "trait",
        EntityKind::TraitImpl => "trait_impl",
        EntityKind::InherentImpl => "inherent_impl",
        EntityKind::Module => "module",
        EntityKind::Variable => "variable",
        EntityKind::Constant => "constant",
        EntityKind::Field => "field",
        EntityKind::Property => "property",
        EntityKind::TypeAlias => "typealias",
        EntityKind::Namespace => "namespace",
        EntityKind::Constructor => "constructor",
        EntityKind::Unknown => "unknown",
        _ => "other",
    }
}

/// Heuristically identify generic placeholders that should not be reduced to bare names.
pub(crate) fn looks_like_type_parameter(name: &str) -> bool {
    name.len() == 1 && name.chars().all(|c| c.is_ascii_uppercase())
}

/// Normalize a name by splitting snake_case/camelCase into space-separated words.
/// This mirrors NameNormalizer from cce_parser without requiring pub access.
pub(crate) fn normalize_name(name: &str) -> String {
    if name.contains('_') || name.contains('-') {
        name.replace('-', "_")
            .split('_')
            .filter(|s| !s.is_empty())
            .map(|s| s.to_lowercase())
            .collect::<Vec<_>>()
            .join(" ")
    } else if name.chars().any(|c| c.is_uppercase()) {
        let mut result = String::new();
        let chars: Vec<char> = name.chars().collect();
        for (i, &c) in chars.iter().enumerate() {
            if c.is_uppercase() {
                if i > 0 {
                    let prev_is_lower = chars[i - 1].is_lowercase();
                    let next_is_lower = i + 1 < chars.len() && chars[i + 1].is_lowercase();
                    if prev_is_lower || next_is_lower {
                        result.push(' ');
                    }
                }
                result.push(c.to_ascii_lowercase());
            } else {
                result.push(c);
            }
        }
        result
    } else {
        name.to_string()
    }
}
