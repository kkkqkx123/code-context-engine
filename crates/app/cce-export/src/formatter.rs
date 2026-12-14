//! Markdown formatter for export
//!
//! This module provides functionality to format file documents as Markdown.

/// A node in the entity hierarchy tree
mod core;
mod render;
mod summary;
mod text;
mod tree;
mod types;

#[cfg(test)]
mod tests;

pub(crate) use core::{kind_label_lowercase, looks_like_type_parameter, normalize_name};
pub use summary::{format_summary_entity_labels, metadata_from_summary_view};
pub(crate) use types::EntityNode;
pub use types::{FileExportMetadata, MarkdownFormatter};
