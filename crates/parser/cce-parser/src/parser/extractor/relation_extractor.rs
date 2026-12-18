//! Relation extractor for semantic relation extraction
//!
//! Extracts relations (calls, dependencies) between entities using tree-sitter queries.
//!
//! # Design Principles
//!
//! - **Deferred Resolution**: Calee names are stored as strings, resolved later by IndexBuilder
//! - **Caller Identification**: Uses entity stack to find current caller
//! - **Stateless Output**: Output structures are self-contained
//!
//! # Layout
//!
//! - `entity_index` - Caller lookup over extracted entities
//! - `relation_handlers` - Capture selection, callee naming and type mapping
//! - `call_extractor` - Single call-match to relation conversion
//! - `dependency_extractor` - Dependency-match conversion and import dedup
//! - `require_filter` - Shadowed `require()` filtering (JS/TS)
//! - `tests` - Extraction tests

mod call_extractor;
mod dependency_extractor;
mod entity_index;
mod relation_handlers;
mod require_filter;

use crate::tree_sitter_query::error::TreeSitterQueryError;
use crate::tree_sitter_query::executor::QueryExecutor;
use crate::tree_sitter_query::loader::{QueryLoader, QueryType};
use cce_types::language::Language;
use cce_types::{Entity, Relation};
use std::sync::Arc;
use tree_sitter::Tree;

use call_extractor::{deduplicate_call_relations, extract_macro_inner_calls, process_call_match};
use dependency_extractor::{
    compose_rust_use_list_target, deduplicate_generic_import_relations,
    deduplicate_identical_relations, deduplicate_nested_using_relations, process_dependency_match,
};
use entity_index::EntityIndex;
use relation_handlers::{extract_impl_block_relations, find_dependency_capture};
use require_filter::{is_ruby_mixin_call, is_shadowed_require};

/// Relation extractor
///
/// Extracts relations between entities using tree-sitter queries.
pub struct RelationExtractor {
    /// Query executor
    query_executor: Arc<QueryExecutor>,
    /// Optional plugin registry for the `LangHeuristics` call-level hook
    /// (custom languages only; built-in languages never consult plugins).
    heuristics_registry: Option<Arc<cce_plugin::PluginRegistry>>,
}

impl RelationExtractor {
    /// Create a new relation extractor
    pub fn new() -> Self {
        Self {
            query_executor: Arc::new(QueryExecutor::new()),
            heuristics_registry: None,
        }
    }

    /// Create with custom query executor
    pub fn with_executor(executor: Arc<QueryExecutor>) -> Self {
        Self {
            query_executor: executor,
            heuristics_registry: None,
        }
    }

    /// Attach a plugin registry for the `LangHeuristics` call-level hook.
    ///
    /// Only custom languages consult plugins, and only when the built-in
    /// tables miss; without a registry every custom call stays conservative.
    pub fn with_heuristics_registry(mut self, registry: Arc<cce_plugin::PluginRegistry>) -> Self {
        self.heuristics_registry = Some(registry);
        self
    }

    /// Replace the heuristics registry in place.
    pub fn set_heuristics_registry(&mut self, registry: Arc<cce_plugin::PluginRegistry>) {
        self.heuristics_registry = Some(registry);
    }

    /// Extract relations from source code
    ///
    /// # Arguments
    ///
    /// * `tree` - Parsed tree-sitter tree
    /// * `source` - Source code string
    /// * `language` - Programming language
    /// * `entities` - Previously extracted entities (for source identification)
    /// * `file_id` - File ID for file-level relations (imports, exports, etc.)
    ///
    /// # Returns
    ///
    /// * `Ok(Vec<Relation>)` - List of relations (unresolved)
    /// * `Err(TreeSitterQueryError)` - If query execution fails
    pub fn extract(
        &self,
        tree: &Tree,
        source: &str,
        language: &Language,
        entities: &[Entity],
        file_id: Option<i64>,
    ) -> Result<Vec<Relation>, TreeSitterQueryError> {
        let mut relations = Vec::new();

        // One traversal for both query types when available; each consumer
        // falls back to its own execution when its matches are absent.
        let combined = self
            .query_executor
            .execute_combined_query(
                tree,
                source,
                language,
                &[QueryType::Call, QueryType::Dependency],
            )
            .unwrap_or_default();
        let mut call_matches: Option<Vec<crate::tree_sitter_query::executor::QueryMatch>> = None;
        let mut dep_matches: Option<Vec<crate::tree_sitter_query::executor::QueryMatch>> = None;
        for (qt, ms) in combined {
            match qt {
                QueryType::Call => call_matches = Some(ms),
                QueryType::Dependency => dep_matches = Some(ms),
                _ => {}
            }
        }

        // Extract call relations
        let call_relations = self.extract_calls_with_matches(
            call_matches.as_deref(),
            tree,
            source,
            language,
            entities,
            file_id,
        )?;
        relations.extend(call_relations);

        // Extract dependency relations (file-level)
        let dep_relations = self.extract_dependencies_with_matches(
            dep_matches.as_deref(),
            tree,
            source,
            language,
            entities,
            file_id,
        )?;
        relations.extend(dep_relations);

        Ok(relations)
    }

    /// Extract call relations, optionally over pre-executed matches.
    fn extract_calls_with_matches(
        &self,
        provided: Option<&[crate::tree_sitter_query::executor::QueryMatch]>,
        tree: &Tree,
        source: &str,
        language: &Language,
        entities: &[Entity],
        file_id: Option<i64>,
    ) -> Result<Vec<Relation>, TreeSitterQueryError> {
        // Template and style languages declare no call query: they have no
        // call semantics, so absence yields no relations instead of an error.
        if !matches!(language, Language::Custom(_))
            && !QueryLoader::supports_builtin_query(*language, QueryType::Call)
        {
            return Ok(Vec::new());
        }
        let owned_matches;
        let matches: &[crate::tree_sitter_query::executor::QueryMatch] = match provided {
            Some(m) => m,
            None => {
                owned_matches = self
                    .query_executor
                    .execute_call_query(tree, source, language)?;
                &owned_matches
            }
        };

        // Build entity index for efficient caller lookup
        let entity_index = EntityIndex::new(entities);

        let mut relations = Vec::new();

        for mat in matches {
            // Ruby mixin declarations parse as calls; the mixin dependency
            // patterns already cover them, so the call-shaped duplicate is
            // dropped (mirrors the shadowed-require filter below).
            if is_ruby_mixin_call(mat, language, source) {
                continue;
            }
            if let Some(relation) = process_call_match(
                mat,
                &entity_index,
                language,
                file_id,
                tree,
                source,
                self.heuristics_registry.as_deref(),
            ) {
                relations.push(relation);
            }
        }

        // Rust macro bodies are opaque to the call query; recover calls in
        // formatting-macro arguments (`println!("{}", run())`).
        if *language == Language::Rust {
            let function_names: std::collections::HashSet<String> = entities
                .iter()
                .filter(|e| e.kind.is_function_like())
                .map(|e| e.name.clone())
                .collect();
            relations.extend(extract_macro_inner_calls(
                matches,
                &entity_index,
                language,
                file_id,
                tree,
                source,
                &function_names,
            ));
        }

        deduplicate_call_relations(&mut relations);

        Ok(relations)
    }

    /// Extract dependency relations, optionally over pre-executed matches.
    fn extract_dependencies_with_matches(
        &self,
        provided: Option<&[crate::tree_sitter_query::executor::QueryMatch]>,
        tree: &Tree,
        source: &str,
        language: &Language,
        entities: &[Entity],
        file_id: Option<i64>,
    ) -> Result<Vec<Relation>, TreeSitterQueryError> {
        // Languages without a declared dependency query have no dependency
        // semantics; absence yields no relations instead of an error.
        if !matches!(language, Language::Custom(_))
            && !QueryLoader::supports_builtin_query(*language, QueryType::Dependency)
        {
            return Ok(Vec::new());
        }
        let owned_matches;
        let matches: &[crate::tree_sitter_query::executor::QueryMatch] = match provided {
            Some(m) => m,
            None => {
                owned_matches = self
                    .query_executor
                    .execute_dependency_query(tree, source, language)?;
                &owned_matches
            }
        };

        let entity_index = EntityIndex::new(entities);
        let mut relations = Vec::new();

        for mat in matches {
            // Rust `use prefix::{item}` matches carry the prefix and the
            // item as separate captures; compose the full item path first.
            if let Some(composed) = compose_rust_use_list_target(mat, source) {
                if let Some(relation) =
                    process_dependency_match(&composed, file_id, &entity_index, language, source)
                {
                    relations.push(relation);
                }
                continue;
            }
            if let Some(dep_capture) = find_dependency_capture(mat, source) {
                if is_shadowed_require(mat, dep_capture, entities, language, source) {
                    continue;
                }
                if let Some(relation) =
                    process_dependency_match(dep_capture, file_id, &entity_index, language, source)
                {
                    relations.push(relation);
                }
            }
        }

        // Derive impl-block structural relations from parsed entities.
        // Impl blocks are parsed once during entity extraction; the
        // dependency query does not re-match impl_item nodes.
        relations.extend(extract_impl_block_relations(entities));

        deduplicate_generic_import_relations(&mut relations);
        deduplicate_nested_using_relations(&mut relations);
        deduplicate_identical_relations(&mut relations);

        Ok(relations)
    }

    // Note: resolve_local_calls and calculate_call_order have been moved to
    // relation::LocalCallResolver to maintain separation of concerns:
    // - parser module: Extracts raw semantic data
    // - relation module: Resolves and indexes relationships
}

impl Default for RelationExtractor {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests;
