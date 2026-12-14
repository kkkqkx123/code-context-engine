//! Label and description shaping.

use super::*;
use std::collections::{HashMap, HashSet};

use crate::aggregator::EntityNlDocument;

impl MarkdownFormatter {
    pub(crate) fn format_related(
        &self,
        related: &[super::super::aggregator::RelatedEntity],
    ) -> String {
        related
            .iter()
            .map(|r| {
                let loc = r
                    .location
                    .map(|l| format!(":{}", l.start_position.row + 1))
                    .unwrap_or_default();
                let file = r
                    .file_path
                    .as_ref()
                    .map(|f| format!(" in {}", f))
                    .unwrap_or_default();
                format!("`{}` ({}{}{})", r.name, r.relation_type, loc, file)
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Convert a potentially absolute path to a relative path based on project_root
    ///
    /// Uses the shared component-safe relativization; the former CWD-based
    /// fallback was removed because it made the result depend on the runtime
    /// working directory.
    pub(crate) fn make_relative(&self, path: &str) -> String {
        if self.project_root.as_os_str().is_empty() {
            return path.replace('\\', "/");
        }
        super::super::path_utils::relative_source_path(path, &self.project_root)
            .to_string_lossy()
            .replace('\\', "/")
    }

    /// Check if a description is redundant (just restates entity name + kind words)
    ///
    /// Many BM25-template descriptions simply repeat the entity name and generic type
    /// indicators (e.g., "function", "entity", "variable"). These add no value when
    /// the entity header already displays "Kind: name".
    ///
    /// A description is considered redundant if every word in it is either:
    /// - Part of the entity name (accounting for camelCase, snake_case, etc.)
    /// - A generic entity type word (e.g., "function", "struct", "entity")
    pub(crate) fn is_description_redundant(&self, description: &str, entity_name: &str) -> bool {
        let desc_lower = description.to_lowercase();

        // Entity name decomposed into individual words (camelCase, snake_case, etc.)
        let name_words: HashSet<String> = self
            .decompose_name(entity_name)
            .into_iter()
            .map(|w| w.to_lowercase())
            .collect();

        // Generic type/entity words that add no semantic value beyond the header
        // Note: "module" is intentionally excluded because module descriptions
        // carry semantic meaning (e.g., "race module" vs "unsync module").
        let noise_words: HashSet<&str> = [
            "function", "method", "struct", "class", "enum", "trait", "entity", "variable",
            "constant", "field", "property", "type", "value", "name", "new",
        ]
        .into_iter()
        .collect();

        // Split description into words and check each one
        // Strip trailing punctuation so "field." matches noise word "field"
        let words: Vec<String> = desc_lower
            .split(|c: char| c.is_whitespace() || c == '_' || c == '-')
            .filter(|s| !s.is_empty())
            .map(|w| {
                w.trim_end_matches(|c: char| c.is_ascii_punctuation())
                    .to_string()
            })
            .filter(|s| !s.is_empty())
            .collect();

        if words.is_empty() {
            return true;
        }

        // If ALL words are either name words or noise words, it's redundant
        words
            .iter()
            .all(|w| name_words.contains(w.as_str()) || noise_words.contains(w.as_str()))
    }

    /// Decompose an identifier into individual words
    ///
    /// Handles camelCase, PascalCase, snake_case, SCREAMING_CASE:
    /// - "OnceBox" → ["once", "box"]
    /// - "INCOMPLETE" → ["incomplete"]
    /// - "get_or_init" → ["get", "or", "init"]
    /// - "OnceNonZeroUsize" → ["once", "non", "zero", "usize"]
    /// - "XMLParser" → ["xml", "parser"]
    /// - "my-variable" → ["my", "variable"]
    pub(crate) fn decompose_name(&self, name: &str) -> Vec<String> {
        if name.is_empty() {
            return vec![];
        }

        // Step 1: Replace all separators with spaces (snake_case, kebab-case)
        let normalized: String = name.replace(['_', '-'], " ");

        // Step 2: Insert spaces at camelCase boundaries
        let mut with_boundaries = String::new();
        let chars: Vec<char> = normalized.chars().collect();

        for i in 0..chars.len() {
            let c = chars[i];

            if c.is_uppercase() && i > 0 {
                let prev = chars[i - 1];
                if prev != ' ' {
                    let insert_space = if prev.is_lowercase() {
                        // camelCase boundary: "getUser" → get|User
                        true
                    } else if prev.is_uppercase()
                        && i + 1 < chars.len()
                        && chars[i + 1].is_lowercase()
                    {
                        // End of acronym: "XMLParser" → XML|Parser
                        true
                    } else if prev.is_ascii_digit() {
                        // Digit boundary: "user2Name" → user2|Name
                        true
                    } else {
                        false
                    };

                    if insert_space {
                        with_boundaries.push(' ');
                    }
                }
            }

            with_boundaries.push(c);
        }

        // Step 3: Split on whitespace and normalize to lowercase
        with_boundaries
            .split_whitespace()
            .map(|s| s.to_lowercase())
            .collect()
    }

    /// Format line information from a span
    ///
    /// Returns ` (in line N)` for single-line spans,
    /// or ` (in line N-M)` for multi-line spans.
    /// Returns empty string if span has no meaningful line info (row == 0).
    pub(crate) fn format_line_info(&self, span: &cce_types::Span) -> String {
        // Skip if span is unset (both bytes are 0)
        if span.start_byte == 0 && span.end_byte == 0 {
            return String::new();
        }

        let start = span.start_position.row;
        let end = span.end_position.row;

        // Convert from 0-based to 1-based
        let start_line = start + 1;
        let end_line = end + 1;

        if start_line == end_line {
            format!(" (line {})", start_line)
        } else {
            format!(" (line {}-{})", start_line, end_line)
        }
    }

    /// Format entity modifiers as a space-separated prefix string
    pub(crate) fn format_modifiers(modifiers: &[String]) -> String {
        let filtered: Vec<&str> = modifiers
            .iter()
            .map(|modifier| modifier.trim())
            .filter(|modifier| Self::is_significant_modifier(modifier))
            .collect();

        if filtered.is_empty() {
            String::new()
        } else {
            format!("{} ", filtered.join(" "))
        }
    }

    /// Format the file summary as a compact metadata line.
    ///
    /// Includes the natural language summary text, entity list with kinds,
    /// and line count to provide a complete file overview in export.
    pub(crate) fn format_summary(
        &self,
        summary: &super::super::summary_view::ExportSummaryView,
        entities: &[EntityNlDocument],
    ) -> Option<String> {
        let mut parts = Vec::new();

        if !summary.summary_text.is_empty() {
            parts.push(summary.summary_text.clone());
        }

        if !summary.main_entities.is_empty() {
            let mut entity_lookup: HashMap<&str, &EntityNlDocument> = HashMap::new();
            for entity in entities {
                entity_lookup.entry(entity.name.as_str()).or_insert(entity);
            }
            let labels = format_summary_entity_labels(&summary.main_entities, &entity_lookup);
            if !labels.is_empty() {
                parts.push(format!("entities: {}", labels.join(", ")));
            }
        }

        if summary.line_count > 0 {
            parts.push(format!("{} lines", summary.line_count));
        }

        if parts.is_empty() {
            None
        } else {
            Some(format!("summary: {}", parts.join(" | ")))
        }
    }

    /// Check whether a modifier carries enough semantic value to keep in export output.
    pub(crate) fn is_significant_modifier(modifier: &str) -> bool {
        matches!(
            modifier,
            "async" | "unsafe" | "const" | "static" | "extern" | "mut"
        )
    }
}
