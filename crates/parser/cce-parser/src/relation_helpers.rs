//! Relation helpers for `cce-parser` internal use.
//!
//! The authoritative visibility determination lives in `cce-relation::policy`
//! (per-language modules under `crates/parser/cce_codegraph/src/policy/`).
//! This module provides a lightweight 3-value re-implementation to avoid a
//! circular dependency between `cce-parser` and `cce-relation`. The dispatch
//! structure mirrors the authoritative policy but collapses to
//! `Public/Package/Private`. Keep both sides in sync when adding a language.

use cce_types::entity::{Entity, EntityId};
use cce_types::import::{ReexportRecord, StandardizedImportTable};
use cce_types::language::Language;
use cce_types::{ImportTable, ParseError};
use tree_sitter::Tree;

use crate::parser::extractor::create_extractor;
use crate::parser::extractor::create_extractor_with_registry;

mod common;
mod dart;
mod go;
mod javascript;
mod jvm;
mod python;
mod rust;

/// Visibility of an entity (3-value collapsed model).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    Public,
    Package,
    Private,
}

fn visibility_from_signal(signal: &str, language: &Language) -> Option<Visibility> {
    match language {
        Language::Rust => rust::visibility_from_signal(signal),
        Language::Go => go::visibility_from_signal(signal),
        Language::Python => python::visibility_from_signal(signal),
        Language::Dart => dart::visibility_from_signal(signal),
        Language::Java
        | Language::Kotlin
        | Language::Scala
        | Language::Groovy
        | Language::CSharp => jvm::visibility_from_signal(signal),
        Language::JavaScript | Language::TypeScript | Language::Jsx | Language::Tsx => {
            javascript::visibility_from_signal(signal)
        }
        _ => {
            let t = signal.to_lowercase();
            let t = t.trim();
            if t == "pub" || t == "public" || t == "export" || t == "exported" {
                return Some(Visibility::Public);
            }
            if t == "pub(crate)" || t == "crate" || t == "internal" || t == "package" {
                return Some(Visibility::Package);
            }
            if t == "pub(super)"
                || t == "super"
                || t == "protected"
                || t == "protected internal"
                || t == "private protected"
            {
                return Some(Visibility::Package);
            }
            if t == "pub(self)" || t == "self" || t == "private" {
                return Some(Visibility::Private);
            }
            if t.starts_with("pub(in") {
                return Some(Visibility::Package);
            }
            if t.starts_with("friend") {
                return Some(Visibility::Private);
            }
            None
        }
    }
}

fn visibility_from_name(name: &str, language: &Language) -> Option<Visibility> {
    match language {
        Language::Go => go::visibility_from_name(name),
        Language::Python => python::visibility_from_name(name),
        Language::Dart => dart::visibility_from_name(name),
        Language::JavaScript | Language::TypeScript | Language::Jsx | Language::Tsx => {
            javascript::visibility_from_name(name)
        }
        _ => None,
    }
}

pub fn detect_entity_visibility(entity: &Entity, language: &Language) -> Visibility {
    for modifier in &entity.modifiers {
        if let Some(vis) = visibility_from_signal(&modifier.to_lowercase(), language) {
            return vis;
        }
    }
    if let Some(signal) = entity.metadata.get("visibility")
        && let Some(vis) = visibility_from_signal(&signal.to_lowercase(), language)
    {
        return vis;
    }
    if *language == Language::Python
        && let Some(flag) = entity.metadata.get("is_exported_by_all")
    {
        if flag == "true" {
            return Visibility::Public;
        } else if flag == "false" {
            return Visibility::Private;
        }
    }
    if let Some(vis) = visibility_from_name(&entity.name, language) {
        match language {
            Language::Go | Language::Python | Language::Dart => return vis,
            Language::JavaScript | Language::TypeScript | Language::Jsx | Language::Tsx
                if vis == Visibility::Private =>
            {
                return vis;
            }
            _ => {}
        }
    }
    match language {
        Language::Rust => rust::default_visibility(),
        Language::Go => go::default_visibility(&entity.name),
        Language::Python => python::default_visibility(&entity.name),
        Language::Dart => dart::default_visibility(&entity.name),
        // Kotlin and Groovy default to public, matching the authoritative
        // policy; Java and Scala stay package-private.
        Language::Kotlin | Language::Groovy => Visibility::Public,
        Language::Java | Language::Scala | Language::CSharp => jvm::default_visibility(),
        Language::JavaScript | Language::TypeScript | Language::Jsx | Language::Tsx => {
            javascript::default_visibility()
        }
        _ => Visibility::Public,
    }
}

/// Export info (subset of cce_codegraph::index::core::ExportInfo).
#[derive(Debug, Clone)]
pub struct ExportInfo {
    pub function_id: EntityId,
    pub function_name: String,
    pub export_type: ExportType,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportType {
    Named,
    Default,
}

pub fn extract_exports_from_entities(entities: &[Entity], language: &Language) -> Vec<ExportInfo> {
    // Explicit-export languages (JS/TS family): when the extractor recorded
    // real `export` statements (`is_exported` metadata), only those symbols
    // are exports. A file without any `export` statement exports nothing,
    // even though its top-level symbols remain addressable by visibility.
    let explicit = matches!(
        language,
        Language::JavaScript | Language::TypeScript | Language::Jsx | Language::Tsx
    ) && entities
        .iter()
        .any(|e| e.metadata.get("is_exported").is_some_and(|v| v == "true"));
    let mut exports = Vec::new();
    for entity in entities {
        if entity.depth > 0 || entity.parent.is_some() {
            continue;
        }
        let is_export = if explicit {
            entity
                .metadata
                .get("is_exported")
                .is_some_and(|v| v == "true")
        } else {
            !matches!(
                detect_entity_visibility(entity, language),
                Visibility::Private
            )
        };
        if is_export {
            let export_type = if entity
                .metadata
                .get("is_default")
                .is_some_and(|v| v == "true")
            {
                ExportType::Default
            } else {
                ExportType::Named
            };
            exports.push(ExportInfo {
                function_id: entity.id,
                function_name: entity.name.clone(),
                export_type,
            });
        }
    }
    exports
}

pub fn extract_imports(
    tree: &Tree,
    source: &str,
    language: &Language,
    _context: Option<()>,
) -> Result<ImportTable, ParseError> {
    extract_imports_with_registry(tree, source, language, None, "")
}

/// Extract imports routing through `SymbolExtract` plugins when a registry is
/// attached. Plugin extractors form the override tier: a non-empty plugin
/// result wins, while a declining plugin falls back to the built-in
/// extractor for built-in languages.
pub fn extract_imports_with_registry(
    tree: &Tree,
    source: &str,
    language: &Language,
    registry: Option<&cce_plugin::PluginRegistry>,
    file_path: &str,
) -> Result<ImportTable, ParseError> {
    let language_str = language.to_string();
    let Some(extractor) =
        create_extractor_with_registry(*language, registry, file_path, &language_str)
    else {
        if matches!(language, Language::Custom(_)) {
            return Err(ParseError::ast_parsing(format!(
                "No extractor available for language: {}",
                language
            )));
        }
        return Ok(ImportTable::from_standardized(
            &StandardizedImportTable::new(""),
        ));
    };

    let mut standardized_imports = extractor.extract_imports(tree, source);
    if standardized_imports.is_empty()
        && registry.is_some()
        && !matches!(language, Language::Custom(_))
        && let Some(builtin) = create_extractor(*language)
    {
        standardized_imports = builtin.extract_imports(tree, source);
    }
    let mut std_table = StandardizedImportTable::new("");
    for import in standardized_imports {
        std_table.add_import(import);
    }
    Ok(ImportTable::from_standardized(&std_table))
}

pub fn extract_reexports(tree: &Tree, source: &str, language: &Language) -> Vec<ReexportRecord> {
    extract_reexports_with_registry(tree, source, language, None, "")
}

/// Reduce standardized exports to re-export records.
///
/// Only exports flagged as re-exports with a source module survive;
/// wildcard and module-less entries drop out here.
fn reexports_from_exports(
    exports: Vec<cce_types::import::StandardizedExport>,
) -> Vec<ReexportRecord> {
    exports
        .into_iter()
        .filter(|export| export.is_reexport && export.target.name != "*")
        .filter_map(|export| {
            let source_module = export.target.source_module.as_deref()?;
            let (original_module, original_name) = match export.target.original_name.as_deref() {
                Some(original) if original.contains("::") => {
                    let (module, name) = original.rsplit_once("::")?;
                    (module.to_string(), name.to_string())
                }
                Some(original) => (source_module.to_string(), original.to_string()),
                None => match source_module.rsplit_once("::") {
                    Some((module, name)) if name == export.target.name => {
                        (module.to_string(), name.to_string())
                    }
                    _ => (source_module.to_string(), export.target.name.clone()),
                },
            };
            if export.target.name.is_empty()
                || original_module.is_empty()
                || original_name.is_empty()
            {
                return None;
            }
            Some(ReexportRecord::new(
                export.target.name.clone(),
                original_module,
                original_name,
            ))
        })
        .collect()
}

/// Extract the import table and re-export records of one file in a
/// single extractor pass.
///
/// The extractor (plugin chain or built-in) is created once and both
/// streams come from [`SymbolExtractor::extract_imports_and_exports`],
/// so per-file parsing pays one registry lookup and, for extractors
/// that override the combined method, one tree walk. Failure semantics
/// match the separate entries exactly: a missing extractor for a
/// custom language fails the import stream while re-exports stay
/// empty; an empty stream from a plugin still falls back to the
/// built-in extractor for that stream alone.
pub fn extract_imports_and_reexports_with_registry(
    tree: &Tree,
    source: &str,
    language: &Language,
    registry: Option<&cce_plugin::PluginRegistry>,
    file_path: &str,
) -> (Result<ImportTable, ParseError>, Vec<ReexportRecord>) {
    let language_str = language.to_string();
    let Some(extractor) =
        create_extractor_with_registry(*language, registry, file_path, &language_str)
    else {
        if matches!(language, Language::Custom(_)) {
            tracing::warn!(
                language = %language,
                "Re-export extraction skipped; no extractor available, cross-file re-exports will be incomplete"
            );
            return (
                Err(ParseError::ast_parsing(format!(
                    "No extractor available for language: {}",
                    language
                ))),
                Vec::new(),
            );
        }
        return (
            Ok(ImportTable::from_standardized(
                &StandardizedImportTable::new(""),
            )),
            Vec::new(),
        );
    };

    let (mut standardized_imports, mut standardized_exports) =
        extractor.extract_imports_and_exports(tree, source);
    if registry.is_some() && !matches!(language, Language::Custom(_)) {
        if standardized_imports.is_empty()
            && let Some(builtin) = create_extractor(*language)
        {
            standardized_imports = builtin.extract_imports(tree, source);
        }
        if standardized_exports.is_empty()
            && let Some(builtin) = create_extractor(*language)
        {
            standardized_exports = builtin.extract_exports(tree, source);
        }
    }
    let mut std_table = StandardizedImportTable::new("");
    for import in standardized_imports {
        std_table.add_import(import);
    }
    (
        Ok(ImportTable::from_standardized(&std_table)),
        reexports_from_exports(standardized_exports),
    )
}

/// Extract re-exports routing through `SymbolExtract` plugins when a registry
/// is attached. Plugin exports carrying source module linkage become
/// re-export records alongside built-in ones.
pub fn extract_reexports_with_registry(
    tree: &Tree,
    source: &str,
    language: &Language,
    registry: Option<&cce_plugin::PluginRegistry>,
    file_path: &str,
) -> Vec<ReexportRecord> {
    let language_str = language.to_string();
    let Some(extractor) =
        create_extractor_with_registry(*language, registry, file_path, &language_str)
    else {
        if matches!(language, Language::Custom(_)) {
            tracing::warn!(
                language = %language,
                "Re-export extraction skipped; no extractor available, cross-file re-exports will be incomplete"
            );
        }
        return Vec::new();
    };
    let mut exports = extractor.extract_exports(tree, source);
    if exports.is_empty()
        && registry.is_some()
        && !matches!(language, Language::Custom(_))
        && let Some(builtin) = create_extractor(*language)
    {
        exports = builtin.extract_exports(tree, source);
    }
    reexports_from_exports(exports)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::AstParser;
    use std::collections::BTreeSet;

    fn import_set(table: &ImportTable) -> BTreeSet<(String, String)> {
        table
            .all_standardized_imports()
            .iter()
            .map(|import| (import.source.clone(), import.target.local_name.clone()))
            .collect()
    }

    fn reexport_set(records: &[ReexportRecord]) -> BTreeSet<(String, String, String)> {
        records
            .iter()
            .map(|record| {
                (
                    record.local_name.clone(),
                    record.original_module.clone(),
                    record.original_name.clone(),
                )
            })
            .collect()
    }

    fn assert_combined_matches_separate(source: &str, language: Language) {
        let mut parser = AstParser::new();
        let (tree, _) = parser
            .parse_with_tree(source, &language)
            .expect("fixture parses");

        let separate_table = extract_imports_with_registry(&tree, source, &language, None, "")
            .expect("separate import extraction succeeds");
        let separate_reexports =
            extract_reexports_with_registry(&tree, source, &language, None, "");

        let (combined_result, combined_reexports) =
            extract_imports_and_reexports_with_registry(&tree, source, &language, None, "");
        let combined_table = combined_result.expect("combined import extraction succeeds");

        assert_eq!(
            import_set(&combined_table),
            import_set(&separate_table),
            "combined import set drifted for {language}"
        );
        assert_eq!(
            reexport_set(&combined_reexports),
            reexport_set(&separate_reexports),
            "combined re-export set drifted for {language}"
        );
    }

    #[test]
    fn combined_matches_separate_rust() {
        assert_combined_matches_separate(
            "use std::collections::HashMap;\npub use crate::types::Widget;\npub use crate::types::{Gadget, Sprocket as Cog};\npub fn visible() {}\nfn hidden() {}\n",
            Language::Rust,
        );
    }

    #[test]
    fn combined_matches_separate_javascript() {
        assert_combined_matches_separate(
            "import { readFile } from 'node:fs';\nexport { helper } from './helper.js';\nexport const local = 1;\n",
            Language::JavaScript,
        );
    }

    #[test]
    fn combined_matches_separate_python() {
        assert_combined_matches_separate(
            "import os\nfrom pkg.mod import thing\n",
            Language::Python,
        );
    }
}
