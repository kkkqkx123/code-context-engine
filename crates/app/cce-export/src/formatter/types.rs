//! Entity hierarchy tree.

use std::path::PathBuf;

use crate::aggregator::EntityNlDocument;

#[derive(Clone)]
pub(crate) struct EntityNode {
    /// The entity itself (for containers, the header entity)
    pub(crate) entity: EntityNlDocument,
    /// Child entities contained within this entity
    pub(crate) children: Vec<EntityNode>,
    /// Whether this entity is a container type
    pub(crate) is_container: bool,
}

/// File-level metadata for direct export formatting.
///
/// Provides the same file-level context as `FileNlDocument` but is decoupled
/// from the aggregation pipeline, allowing the direct exporter to supply
/// metadata independently.
#[derive(Debug, Clone, Default)]
pub struct FileExportMetadata {
    /// File-level documentation comment (from //! crate/module doc)
    pub file_doc_comment: Option<String>,
    /// Import list
    pub imports: Vec<String>,
    /// Export list
    pub exports: Vec<String>,
    /// Formatted summary line (e.g. "summary: <text> | entities: ... | N lines")
    pub summary_line: Option<String>,
}

/// Markdown formatter
///
/// Formats file documents as Markdown for export.
pub struct MarkdownFormatter {
    /// Project root directory (for computing relative paths)
    pub(crate) project_root: PathBuf,
}
