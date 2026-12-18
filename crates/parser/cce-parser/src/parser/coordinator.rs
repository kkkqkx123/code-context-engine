//! Parse coordinator for orchestrating the parsing pipeline
//!
//! This module provides a high-level coordinator that manages the entire parsing
//! process through a pipeline of stages.
//!
//! # Architecture
//!
//! ```text
//! ParseCoordinator
//!   ├── Components (shared components)
//!   └── ParseContext (execution context)
//! ```
//!
//! # Design Principles
//!
//! - **Separation of Concerns**: Coordination logic is separate from business logic
//! - **Static Pipeline**: No dynamic dispatch, fixed pipeline execution

use crate::parser::components::Components;
use crate::parser::context::ParseContext;
use crate::parser::diagnostics::ParseDiagnostics;
use crate::parser::embedded_types::EmbeddedParseConfig;
use crate::parser::helpers;
use crate::parser::pipeline;
use cce_metrics::ParserMetrics;
use cce_types::language::{Language, LanguageInfo};
use cce_types::{ParseError, ParsedFile, RawRelationData};
use std::sync::Arc;

/// Main coordinator for the parsing process
///
/// This is the top-level entry point for parsing. It manages the component
/// registry and executes the parse pipeline.
pub struct ParseCoordinator {
    components: Components,
    /// Accepted AST depth, applied to the shared tree parser.
    ///
    /// Stored alongside the components so clones keep the configured
    /// value instead of silently falling back to the parser default.
    ast_max_depth: usize,
    /// Accepted converted-node count, applied to the shared tree parser.
    ///
    /// Stored for the same reason as the depth value above.
    ast_max_nodes: usize,
    /// Monitoring metrics (optional)
    metrics: Option<Arc<ParserMetrics>>,
    /// Plugin registry for `SymbolExtract` import and re-export extraction.
    plugin_registry: Option<Arc<cce_plugin::PluginRegistry>>,
}

impl Clone for ParseCoordinator {
    fn clone(&self) -> Self {
        // Preserve the plugin registry so cloned coordinators keep the same
        // symbol extraction behavior; components are rebuilt with it.
        let mut components = match &self.plugin_registry {
            Some(registry) => Components::with_plugin_registry(Arc::clone(registry)),
            None => Components::new(),
        };
        components.set_ast_max_depth(self.ast_max_depth);
        components.set_ast_max_nodes(self.ast_max_nodes);
        Self {
            components,
            ast_max_depth: self.ast_max_depth,
            ast_max_nodes: self.ast_max_nodes,
            metrics: self.metrics.clone(),
            plugin_registry: self.plugin_registry.clone(),
        }
    }
}

impl ParseCoordinator {
    /// Create a new parse coordinator
    pub fn new() -> Self {
        let mut components = Components::new();
        components.set_ast_max_depth(cce_parser_core::DEFAULT_MAX_AST_DEPTH);
        components.set_ast_max_nodes(cce_parser_core::DEFAULT_MAX_AST_NODES);
        Self {
            components,
            ast_max_depth: cce_parser_core::DEFAULT_MAX_AST_DEPTH,
            ast_max_nodes: cce_parser_core::DEFAULT_MAX_AST_NODES,
            metrics: None,
            plugin_registry: None,
        }
    }

    /// Create a new parse coordinator wired with the plugin registry for the
    /// `LangHeuristics` entity-kind hook.
    pub fn with_plugin_registry(registry: Arc<cce_plugin::PluginRegistry>) -> Self {
        let mut components = Components::with_plugin_registry(Arc::clone(&registry));
        components.set_ast_max_depth(cce_parser_core::DEFAULT_MAX_AST_DEPTH);
        components.set_ast_max_nodes(cce_parser_core::DEFAULT_MAX_AST_NODES);
        Self {
            components,
            ast_max_depth: cce_parser_core::DEFAULT_MAX_AST_DEPTH,
            ast_max_nodes: cce_parser_core::DEFAULT_MAX_AST_NODES,
            metrics: None,
            plugin_registry: Some(registry),
        }
    }

    /// Create a new parse coordinator with custom embedded parse config
    pub fn with_embedded_config(config: EmbeddedParseConfig) -> Self {
        let mut components = Components::with_embedded_config(config);
        components.set_ast_max_depth(cce_parser_core::DEFAULT_MAX_AST_DEPTH);
        components.set_ast_max_nodes(cce_parser_core::DEFAULT_MAX_AST_NODES);
        Self {
            components,
            ast_max_depth: cce_parser_core::DEFAULT_MAX_AST_DEPTH,
            ast_max_nodes: cce_parser_core::DEFAULT_MAX_AST_NODES,
            metrics: None,
            plugin_registry: None,
        }
    }

    /// Create a new parse coordinator with a seeded entity ID counter.
    ///
    /// Hot-update paths reuse the raw `EntityId` space of the previously
    /// indexed epoch, so the counter is seeded one above the existing maximum
    /// to avoid collisions between freshly parsed and unchanged entities.
    pub fn with_entity_id_seed(seed: u64) -> Self {
        let mut components = Components::with_entity_id_seed(seed);
        components.set_ast_max_depth(cce_parser_core::DEFAULT_MAX_AST_DEPTH);
        components.set_ast_max_nodes(cce_parser_core::DEFAULT_MAX_AST_NODES);
        Self {
            components,
            ast_max_depth: cce_parser_core::DEFAULT_MAX_AST_DEPTH,
            ast_max_nodes: cce_parser_core::DEFAULT_MAX_AST_NODES,
            metrics: None,
            plugin_registry: None,
        }
    }

    /// Set monitoring metrics
    pub fn with_metrics(mut self, metrics: Arc<ParserMetrics>) -> Self {
        self.metrics = Some(metrics);
        self
    }

    /// Apply the license header filtering configuration to the parse
    /// components.
    pub fn with_license_config(mut self, config: cce_config::LicenseHeaderConfig) -> Self {
        self.components.set_license_config(config);
        self
    }

    /// Replace the license header filtering configuration after construction.
    pub fn set_license_config(&mut self, config: cce_config::LicenseHeaderConfig) {
        self.components.set_license_config(config);
    }

    /// Replace the accepted AST depth on the shared tree parser.
    ///
    /// The value is stored on the coordinator so clones keep it; a lower
    /// value only routes deeper subtrees into the counted truncation path.
    pub fn set_ast_max_depth(&mut self, max_depth: usize) {
        self.ast_max_depth = max_depth;
        self.components.set_ast_max_depth(max_depth);
    }

    /// Replace the accepted AST depth and return the coordinator.
    pub fn with_ast_max_depth(mut self, max_depth: usize) -> Self {
        self.set_ast_max_depth(max_depth);
        self
    }

    /// Replace the accepted converted-node count on the shared tree parser.
    ///
    /// The value is stored on the coordinator so clones keep it; over-limit
    /// subtrees route into the counted truncation path.
    pub fn set_ast_max_nodes(&mut self, max_nodes: usize) {
        self.ast_max_nodes = max_nodes;
        self.components.set_ast_max_nodes(max_nodes);
    }

    /// Replace the accepted converted-node count and return the coordinator.
    pub fn with_ast_max_nodes(mut self, max_nodes: usize) -> Self {
        self.set_ast_max_nodes(max_nodes);
        self
    }

    /// Set monitoring metrics after construction
    pub fn set_metrics(&mut self, metrics: Arc<ParserMetrics>) {
        self.metrics = Some(metrics);
    }

    /// Replace the plugin registry after construction without discarding
    /// other coordinator configuration.
    pub fn set_plugin_registry(&mut self, registry: Arc<cce_plugin::PluginRegistry>) {
        self.components.set_plugin_registry(Arc::clone(&registry));
        self.plugin_registry = Some(registry);
    }

    /// Parse a file and return structured result
    ///
    /// This is the main entry point for parsing. It creates a parse context,
    /// executes the pipeline, and builds the final result.
    pub fn parse(&mut self, file_path: &str, content: &str) -> Result<ParsedFile, ParseError> {
        self.parse_detailed(file_path, content)
            .map(|(parsed, _)| parsed)
    }

    /// Parse a file and report whether the syntax tree contained errors.
    ///
    /// The flag is true when tree-sitter produced a partial tree: parsing
    /// succeeded but entities inside error regions may be missing, so the
    /// caller should mark the file degraded.
    pub fn parse_detailed(
        &mut self,
        file_path: &str,
        content: &str,
    ) -> Result<(ParsedFile, bool), ParseError> {
        let (parsed, diagnostics) = self.parse_detailed_with_diagnostics(file_path, content)?;
        Ok((parsed, diagnostics.has_syntax_errors))
    }

    /// Parse a file and return the parsed result plus read-only diagnostics.
    ///
    /// The diagnostics are observational: they do not change entity extraction
    /// and are not persisted with the parsed file.
    pub fn parse_detailed_with_diagnostics(
        &mut self,
        file_path: &str,
        content: &str,
    ) -> Result<(ParsedFile, ParseDiagnostics), ParseError> {
        let start = std::time::Instant::now();

        // Create context
        let mut context = ParseContext::new(file_path.to_string(), content.to_string());

        // Execute pipeline
        let result = pipeline::execute_full(&mut context, &mut self.components);

        // Record metrics if enabled
        if let Some(metrics) = &self.metrics {
            let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
            let success = result.is_ok();

            metrics.record_parse(elapsed_ms, success);
        }

        match result {
            Ok(()) => {
                let diagnostics = ParseDiagnostics {
                    has_syntax_errors: context.has_syntax_errors,
                    syntax_error_spans: std::mem::take(&mut context.syntax_diagnostics),
                    coarse_tag: context.syntax_diagnostic_tag,
                };
                let parsed = self.build_result(context, start)?;
                Ok((parsed, diagnostics))
            }
            Err(e) => Err(e),
        }
    }

    /// Parse with pre-detected language info
    pub fn parse_with_language_info(
        &mut self,
        file_path: &str,
        content: &str,
        language_info: &LanguageInfo,
    ) -> Result<ParsedFile, ParseError> {
        self.parse_with_language_info_detailed(file_path, content, language_info)
            .map(|(parsed, _)| parsed)
    }

    /// Parse with pre-detected language info and report syntax errors.
    ///
    /// The flag mirrors [`ParseCoordinator::parse_detailed`]: a partial
    /// tree-sitter result whose error regions may hide entities.
    pub fn parse_with_language_info_detailed(
        &mut self,
        file_path: &str,
        content: &str,
        language_info: &LanguageInfo,
    ) -> Result<(ParsedFile, bool), ParseError> {
        let (parsed, diagnostics) = self.parse_with_language_info_detailed_with_diagnostics(
            file_path,
            content,
            language_info,
        )?;
        Ok((parsed, diagnostics.has_syntax_errors))
    }

    /// Parse with pre-detected language info and return read-only diagnostics.
    pub fn parse_with_language_info_detailed_with_diagnostics(
        &mut self,
        file_path: &str,
        content: &str,
        language_info: &LanguageInfo,
    ) -> Result<(ParsedFile, ParseDiagnostics), ParseError> {
        let start = std::time::Instant::now();

        // Create context with pre-detected language
        let mut context = ParseContext::new(file_path.to_string(), content.to_string());
        context.language_info = Some(language_info.clone());

        // Execute pipeline (skip language detection stage)
        let result = pipeline::execute_skip_language_detection(&mut context, &mut self.components);

        // Record metrics if enabled
        if let Some(metrics) = &self.metrics {
            let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
            let success = result.is_ok();

            metrics.record_parse(elapsed_ms, success);
        }

        match result {
            Ok(()) => {
                let diagnostics = ParseDiagnostics {
                    has_syntax_errors: context.has_syntax_errors,
                    syntax_error_spans: std::mem::take(&mut context.syntax_diagnostics),
                    coarse_tag: context.syntax_diagnostic_tag,
                };
                let parsed = self.build_result(context, start)?;
                Ok((parsed, diagnostics))
            }
            Err(e) => Err(e),
        }
    }

    /// Build the final ParsedFile from context
    fn build_result(
        &self,
        context: ParseContext,
        _start: std::time::Instant,
    ) -> Result<ParsedFile, ParseError> {
        let language = context
            .language()
            .cloned()
            .ok_or_else(|| ParseError::ast_parsing("Language not detected".to_string()))?;

        let source = context.source().to_string();
        let file_path = context.file_path().to_string();
        let tree = context.tree.clone();

        // Merge entities first
        let mut all_entities = context.entities;
        all_entities.extend(context.block_entities);

        // Convert relations to RawRelationData
        let raw_relations: Vec<RawRelationData> = context
            .relations
            .into_iter()
            .map(|r| RawRelationData {
                src: cce_types::EntityId(r.caller_id as u64),
                level: r.caller_level,
                dst_name: r.dst_name().to_string(),
                relation_type: r.relation_type,
                span: r.span,
                stdlib_category: r.stdlib_category,
                argument_count: r.argument_count,
                receiver: r.receiver.clone(),
                argument_texts: r.argument_texts.clone(),
            })
            .collect();

        // Merge block relations
        let mut all_raw_relations = raw_relations;
        all_raw_relations.extend(context.block_relations);

        // Extract cross-block relations for SFC files and TSX/JSX
        let block_relations = if !context.embedded_blocks.is_empty()
            || matches!(
                language,
                Language::Vue | Language::Svelte | Language::Tsx | Language::Jsx
            ) {
            helpers::resolve_cross_block_relations(&context.embedded_blocks, &all_entities)
        } else {
            Vec::new()
        };

        // Extract the import table and named re-exports (Rust `pub use`,
        // JS/TS `export { x } from`) from the AST in one extractor pass
        // (before source is moved into ParsedFile). Resolution happens in
        // the symbol table, so the raw re-export records are enough here.
        // Failure semantics stay split: an import failure only warns and
        // yields no table, while the re-export stream stays empty.
        let (import_table, reexports) = tree
            .as_ref()
            .map(|tree| {
                let registry = self.plugin_registry.as_deref();
                let (result, reexports) =
                    crate::relation_helpers::extract_imports_and_reexports_with_registry(
                        tree, &source, &language, registry, &file_path,
                    );
                let import_table = match result {
                    Ok(table) => Some(table),
                    Err(e) => {
                        tracing::warn!(
                            path = %file_path,
                            error = %e,
                            "Import extraction failed; cross-file relations for this file will be incomplete"
                        );
                        None
                    }
                };
                (import_table, reexports)
            })
            .unwrap_or_default();

        // The full-content hash is computed once here (source is in hand) and
        // reused by the relation build instead of re-hashing.
        let file_hash = Some(cce_utils::hash::calculate_hash(source.as_bytes()));

        let parsed = ParsedFile {
            language,
            path: file_path,
            source: source.into(),
            entities: all_entities,
            local_symbols: context.local_symbols,
            raw_relations: all_raw_relations,
            behavior: Arc::new(context.behavior),
            control_flow: Arc::new(context.control_flow),
            embedded_blocks: context.embedded_blocks,
            block_relations,
            file_doc_comment: context.file_doc_comment,
            file_doc_span: context.file_doc_span,
            import_table,
            reexports,
            file_hash,
        };

        Ok(parsed)
    }
}

impl Default for ParseCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cce_types::EntityKind;

    #[test]
    fn test_entity_id_seed_prevents_hot_update_collision() {
        let code_a = "fn alpha() -> i32 { 1 }\nfn beta() -> i32 { 2 }";
        let code_b = "fn gamma() -> i32 { 3 }\nfn delta() -> i32 { 4 }";

        // Full-index parse: counter starts at 0 and stays monotonic across files.
        let mut full = ParseCoordinator::new();
        let parsed_a = full.parse("a.rs", code_a).expect("parse a");
        let full_ids: std::collections::HashSet<u64> =
            parsed_a.entities.iter().map(|e| e.id.0).collect();
        let max_full = full_ids.iter().copied().max().unwrap_or(0);

        // Hot-update parse: a fresh coordinator is seeded one above the
        // previously indexed maximum (mirrors `max_entity_id_for_epoch`).
        let mut hot = ParseCoordinator::with_entity_id_seed(max_full + 1);
        let parsed_b = hot.parse("b.rs", code_b).expect("parse b");
        let hot_ids: std::collections::HashSet<u64> =
            parsed_b.entities.iter().map(|e| e.id.0).collect();

        assert!(
            full_ids.is_disjoint(&hot_ids),
            "hot-update entity ids must not overlap unchanged full-index ids"
        );
        assert!(
            hot_ids.iter().all(|&id| id > max_full),
            "hot-update entity ids must be seeded above the full-index maximum"
        );
    }

    #[test]
    fn test_coordinator_parse_rust() {
        let mut coordinator = ParseCoordinator::new();
        let code = r#"
fn main() {
    println!("Hello, World!");
}

fn add(a: i32, b: i32) -> i32 {
    a + b
}
"#;
        let result = coordinator.parse("main.rs", code);
        assert!(result.is_ok());

        let parsed = result.expect("Failed to parse");
        assert_eq!(parsed.language, Language::Rust);
        assert!(!parsed.entities.is_empty());
    }

    #[test]
    fn test_coordinator_computes_file_hash_once_for_relation_build() {
        let mut coordinator = ParseCoordinator::new();
        let code = "fn main() {\n    println!(\"Hello, World!\");\n}\n";
        let parsed = coordinator
            .parse("main.rs", code)
            .expect("rust should parse");

        let expected = cce_utils::hash::calculate_hash(code.as_bytes());
        assert_eq!(
            parsed.file_hash.as_deref(),
            Some(expected.as_str()),
            "parse must attach the full-content hash for the relation build"
        );
    }

    #[test]
    fn test_coordinator_parse_python() {
        let mut coordinator = ParseCoordinator::new();
        let code = r#"
def main():
    print("Hello, World!")

def add(a, b):
    return a + b
"#;
        let result = coordinator.parse("main.py", code);
        assert!(result.is_ok());

        let parsed = result.expect("Failed to parse");
        assert_eq!(parsed.language, Language::Python);
        assert!(!parsed.entities.is_empty());
    }

    #[test]
    fn test_coordinator_c_header_interop_guard_does_not_degrade_parse() {
        let mut coordinator = ParseCoordinator::new();
        let code = r#"
#ifndef _foo_h_
#define _foo_h_
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

struct foo_t
{
    int a;
};

int foo_create(struct foo_t* foo);

#ifdef __cplusplus
}
#endif
#endif /* !_foo_h_ */
"#;

        let (parsed, has_syntax_errors) = coordinator
            .parse_detailed("include/foo.h", code)
            .expect("C header should parse");

        assert!(
            !has_syntax_errors,
            "the C++ interop guard must not corrupt the conditional nesting"
        );

        let names: Vec<&str> = parsed.entities.iter().map(|e| e.name.as_str()).collect();
        assert!(
            names.contains(&"foo_create"),
            "guard-scoped declarations stay reachable: {names:?}"
        );
        assert!(
            names.contains(&"foo_t"),
            "guard-scoped structs stay reachable: {names:?}"
        );
    }

    /// A `.c` file routes to the C grammar, but C++ content (here a
    /// function template) must fall back to the C++ grammar instead of
    /// indexing an ERROR-riddled tree with the template entity lost.
    #[test]
    fn test_coordinator_retries_cpp_in_c_file_with_cpp_grammar() {
        let code = "template <typename T>\n\
                    T clamp_value(T v) { return v; }\n\
                    int plain_add(int a, int b) { return a + b; }\n";
        let mut coordinator = ParseCoordinator::new();
        let (parsed, has_syntax_errors) = coordinator
            .parse_detailed("src/widget.c", code)
            .expect("cpp-in-c file should parse");
        assert_eq!(
            parsed.language,
            Language::Cpp,
            "the C++ grammar must win when the C parse carries errors"
        );
        assert!(
            !has_syntax_errors,
            "the winning C++ parse must be error-free"
        );
        let names: Vec<&str> = parsed.entities.iter().map(|e| e.name.as_str()).collect();
        assert!(
            names.contains(&"clamp_value"),
            "template function stays reachable after adoption: {names:?}"
        );
        assert!(
            names.contains(&"plain_add"),
            "plain function stays reachable after adoption: {names:?}"
        );
    }

    #[test]
    fn test_coordinator_parse_rust_utils_fixture() {
        let mut coordinator = ParseCoordinator::new();
        let code = r#"
use crate::model::User;

pub fn normalize_name(input: &str) -> String {
    input.trim().to_lowercase()
}

pub fn format_user(user: &User) -> String {
    user.display_name()
}
"#;

        let parsed = coordinator
            .parse("src/utils.rs", code)
            .expect("Failed to parse utils fixture");

        let function_names: Vec<_> = parsed
            .entities
            .iter()
            .filter(|entity| entity.kind == EntityKind::Function)
            .map(|entity| entity.name.as_str())
            .collect();

        assert!(
            function_names.contains(&"normalize_name"),
            "normalize_name should survive coordinator parsing"
        );
        assert!(
            function_names.contains(&"format_user"),
            "format_user should survive coordinator parsing"
        );
    }

    #[test]
    fn test_pipeline_stages() {
        use crate::parser::components::Components;
        use crate::parser::context::ParseContext;
        use crate::parser::pipeline;

        let mut components = Components::new();
        let mut context = ParseContext::new("test.rs".to_string(), "fn main() {}".to_string());

        let result = pipeline::execute_full(&mut context, &mut components);

        assert!(result.is_ok());
        assert!(context.language_info.is_some());
        assert!(context.tree.is_some());
        assert!(!context.entities.is_empty());
    }

    #[test]
    fn test_scoped_name_basic() {
        let code = r#"
fn outer_func() {
    fn inner_func() {}
}

struct MyStruct {
    field: i32,
}

impl MyStruct {
    fn method(&self) {}
}
"#;

        let mut coordinator = ParseCoordinator::new();
        let parsed = coordinator.parse("test.rs", code).expect("Failed to parse");

        let scoped_names = parsed.resolve_all_scoped_names();

        assert!(!scoped_names.is_empty(), "Should have some scoped names");

        let has_outer = scoped_names.values().any(|n| n == "outer_func");
        assert!(has_outer, "Should have outer_func");

        let has_struct = scoped_names.values().any(|n| n == "MyStruct");
        assert!(has_struct, "Should have MyStruct");

        let has_method = scoped_names.values().any(|n| n == "MyStruct::method");
        assert!(has_method, "Should have MyStruct::method");
    }

    #[test]
    fn test_scoped_name_consistency_in_single_parse() {
        let code = r#"
fn get_value() -> i32 {
    42
}

fn main() {
    let x = get_value();
    
}
"#;

        let mut coordinator = ParseCoordinator::new();
        let parsed = coordinator.parse("test.rs", code).expect("Failed to parse");

        let scoped_names = parsed.resolve_all_scoped_names();

        assert!(!scoped_names.is_empty());

        let main_fn = parsed
            .entities
            .iter()
            .find(|e| e.name == "main")
            .expect("Should have main function");

        let main_scoped_name = scoped_names
            .get(&main_fn.id)
            .expect("main should have scoped name");

        assert_eq!(main_scoped_name, "main");

        let get_value_fn = parsed
            .entities
            .iter()
            .find(|e| e.name == "get_value")
            .expect("Should have get_value function");

        let get_value_scoped_name = scoped_names
            .get(&get_value_fn.id)
            .expect("get_value should have scoped name");

        assert_eq!(get_value_scoped_name, "get_value");
    }

    #[test]
    fn test_macro_body_facts_not_duplicated() {
        use cce_types::BehaviorFactKind;

        let code = r#"macro_rules! write2 {
    ($dst:expr, $($arg:tt)*) => {
        $dst.write_fmt(format_args!($($arg)*))
    };
    ($dst:expr, $($arg:tt)*) => {
        writeln!($dst, $($arg)*)
    };
}"#;

        let mut coordinator = ParseCoordinator::new();
        let parsed = coordinator
            .parse("test.rs", code)
            .expect("rust should parse");

        let macro_entity = parsed
            .entities
            .iter()
            .find(|e| e.name == "write2" && e.kind == cce_types::EntityKind::Macro)
            .expect("macro entity should exist");
        let facts = parsed
            .behavior
            .get(macro_entity.id)
            .expect("macro behavior entry should exist")
            .facts
            .iter()
            .filter(|f| f.kind == BehaviorFactKind::MacroBody)
            .count();
        assert_eq!(
            facts, 2,
            "each macro rule must produce exactly one MacroBody fact"
        );
    }

    #[test]
    fn test_structural_entity_ids_do_not_collide() {
        let code = r#"
<script>
  let el;
</script>

<div bind:this={el}></div>
"#;

        let mut coordinator = ParseCoordinator::new();
        let parsed = coordinator
            .parse("test.svelte", code)
            .expect("svelte should parse");

        let ids: std::collections::HashSet<u64> = parsed.entities.iter().map(|e| e.id.0).collect();
        assert_eq!(
            ids.len(),
            parsed.entities.len(),
            "entity ids must be unique after structural merge"
        );
    }

    #[test]
    fn test_embedded_block_parent_references_resolve() {
        let code = r#"<script>
class Foo {
  bar() { return 1; }
}
</script>
"#;

        let mut coordinator = ParseCoordinator::new();
        let parsed = coordinator
            .parse("test.vue", code)
            .expect("vue should parse");

        let class_entity = parsed
            .entities
            .iter()
            .find(|e| e.name == "Foo")
            .expect("embedded class entity should exist");
        let method = parsed
            .entities
            .iter()
            .find(|e| e.name == "bar")
            .expect("embedded method entity should exist");
        assert_eq!(
            method.parent,
            Some(class_entity.id),
            "embedded method parent must reference the remapped class id"
        );
    }

    #[test]
    fn test_grouper_drop_stats_count_local_variables() {
        let code = "def compute():\n    total = 40\n    extra = 2\n    return total + extra\n";
        let mut coordinator = ParseCoordinator::new();
        let parsed = coordinator
            .parse("test.py", code)
            .expect("python should parse");
        let result = crate::grouper::PreprocessingPipeline::new().process(&parsed);
        assert!(
            result.stats.dropped_local_variables >= 1,
            "function-local variables must be counted, got {:?}",
            result.stats
        );
    }

    #[test]
    fn test_relation_capture_generation() {
        use cce_types::RelationCapture;

        let code = r#"
fn helper() -> i32 {
    42
}

fn main() {
    let x = helper();
}
"#;

        let mut coordinator = ParseCoordinator::new();
        let parsed = coordinator.parse("test.rs", code).expect("Failed to parse");

        // Verify we have relations
        assert!(!parsed.raw_relations.is_empty(), "Should have relations");

        // Get scoped names
        let scoped_names = parsed.resolve_all_scoped_names();

        // Generate RelationCapture records
        let mut captures = Vec::new();
        for relation in &parsed.raw_relations {
            if let Some(caller_scoped_name) = scoped_names.get(&relation.src)
                && let Some(entity) = parsed.get_entity(relation.src)
            {
                let capture = RelationCapture::new(
                    "test.rs".to_string(),
                    caller_scoped_name.clone(),
                    entity.kind,
                    relation.dst_name.clone(),
                    relation.relation_type,
                    relation.span,
                    1,
                );
                captures.push(capture);
            }
        }

        // Verify captures were created
        assert!(!captures.is_empty(), "Should have relation captures");

        // Verify capture fields
        let capture = &captures[0];
        assert_eq!(capture.file_path, "test.rs");
        assert!(
            !capture.relation_id.is_empty(),
            "relation_id should be generated"
        );
        assert!(
            !capture.caller_scoped_name.is_empty(),
            "caller_scoped_name should be set"
        );
        assert_eq!(capture.symbol_version, 1);
    }
}
