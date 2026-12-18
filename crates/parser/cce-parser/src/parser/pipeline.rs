//! Static parsing pipeline execution.
//!
//! Executes the fixed parsing pipeline in sequence without dynamic dispatch.

use crate::parser::components::Components;
use crate::parser::context::ParseContext;
use crate::parser::cpp_interop_guard;
use crate::parser::stages;
use cce_types::ParseError;
use cce_types::language::Language;
use std::borrow::Cow;

/// Execute the full parsing pipeline on the given context.
///
/// The pipeline is fixed and does not use dynamic dispatch — each step is a
/// direct function call.
pub(crate) fn execute_full(
    context: &mut ParseContext,
    components: &mut Components,
) -> Result<(), ParseError> {
    language_detection(context, components)?;
    ast_parsing(context, components)?;
    entity_extraction(context, components)?;
    control_flow_extraction(context, components)?;
    behavior_extraction(context, components)?;
    doc_comment_processing(context, components)?;
    relation_extraction(context, components)?;
    structural_extraction(context, components)?;
    post_processing(context, components)?;
    Ok(())
}

/// Execute the parsing pipeline skipping language detection (language is
/// already known).
pub(crate) fn execute_skip_language_detection(
    context: &mut ParseContext,
    components: &mut Components,
) -> Result<(), ParseError> {
    ast_parsing(context, components)?;
    entity_extraction(context, components)?;
    control_flow_extraction(context, components)?;
    behavior_extraction(context, components)?;
    doc_comment_processing(context, components)?;
    relation_extraction(context, components)?;
    structural_extraction(context, components)?;
    post_processing(context, components)?;
    Ok(())
}

fn language_detection(
    context: &mut ParseContext,
    components: &mut Components,
) -> Result<(), ParseError> {
    let language_info = components.language_detector.detect(context.file_path())?;
    context.language_info = Some(language_info);
    Ok(())
}

fn ast_parsing(context: &mut ParseContext, components: &mut Components) -> Result<(), ParseError> {
    let mut language = *context
        .language()
        .ok_or_else(|| ParseError::unsupported_language("language not detected"))?;

    if !language.is_supported_for_ast() {
        return Err(ParseError::unsupported_language(language.to_string()));
    }

    let (mut tree, mut had_guard_pair) =
        parse_tree_for_language(context.source(), &language, components)?;

    // Extension-based routing cannot tell C from C++ (notably `.h`), and
    // the wrong sibling grammar turns valid declarations into ERROR
    // regions. When the first tree has errors, retry with the sibling
    // grammar and keep whichever tree carries fewer syntax diagnostics;
    // adoption also switches the context language so every later query
    // stage runs against the grammar that produced the tree.
    if matches!(language, Language::C | Language::Cpp) && tree.root_node().has_error() {
        let sibling = if language == Language::C {
            Language::Cpp
        } else {
            Language::C
        };
        if let Ok((sibling_tree, sibling_guard)) =
            parse_tree_for_language(context.source(), &sibling, components)
        {
            let own_diagnostics =
                crate::parser::diagnostics::collect_syntax_diagnostics(&tree).len();
            let sibling_diagnostics =
                crate::parser::diagnostics::collect_syntax_diagnostics(&sibling_tree).len();
            if sibling_diagnostics < own_diagnostics {
                tracing::warn!(
                    file = %context.file_path(),
                    from = %language,
                    to = %sibling,
                    own_diagnostics,
                    sibling_diagnostics,
                    "Sibling grammar produced fewer syntax errors; adopting it"
                );
                if let Some(info) = context.language_info.as_mut() {
                    info.language = sibling;
                }
                if let Some(info) = context.input.language_info.as_mut() {
                    info.language = sibling;
                }
                language = sibling;
                tree = sibling_tree;
                had_guard_pair = sibling_guard;
            }
        }
    }

    // Syntax errors produce a partial tree that is still consumed downstream;
    // entities inside ERROR regions are silently lost, so surface the fact
    // that this file's index result is degraded.
    let has_syntax_errors = tree.root_node().has_error();
    if has_syntax_errors {
        context.has_syntax_errors = true;
        tracing::warn!(
            file = %context.file_path(),
            language = %language,
            "Parsed with syntax errors; extracted entities may be incomplete"
        );
    }

    // Read-only diagnostics for tooling; never used to repair the AST or
    // to suppress the degraded status computed above.
    context.syntax_diagnostics = crate::parser::diagnostics::collect_syntax_diagnostics(&tree);
    context.syntax_diagnostic_tag = crate::parser::diagnostics::coarse_tag_for_c_cpp(
        context.source(),
        had_guard_pair,
        has_syntax_errors,
    );

    context.tree = Some(tree);
    Ok(())
}

/// Parse `source` with one grammar, applying the C/C++ interop shadow
/// when the language needs it. Returns the tree and whether a guard pair
/// was blanked for it.
fn parse_tree_for_language(
    source: &str,
    language: &Language,
    components: &mut Components,
) -> Result<(tree_sitter::Tree, bool), ParseError> {
    // The C/C++ grammars mis-nest the preprocessor conditionals that wrap
    // `extern "C" { ... }`, so parse a shadow copy with those two brace
    // lines blanked. The shadow is byte-length preserving, so all spans
    // taken from its tree index into the original source unchanged.
    let shadow = cpp_interop_guard::shadow_for_parse(source, language);
    let had_guard_pair = shadow.is_some();
    let parse_source = match shadow {
        Some(shadow) => shadow,
        None => Cow::Borrowed(source),
    };
    let tree = components
        .ast_parser
        .parse_tree_only(&parse_source, language)?;
    Ok((tree, had_guard_pair))
}

fn entity_extraction(
    context: &mut ParseContext,
    components: &mut Components,
) -> Result<(), ParseError> {
    let language = *context
        .language()
        .ok_or_else(|| ParseError::ast_parsing("Language not detected".to_string()))?;

    let tree = context
        .tree
        .as_ref()
        .ok_or_else(|| ParseError::ast_parsing("AST tree not available".to_string()))?;

    // Share one tree traversal across the entity, control-flow, and
    // behavior queries when the language supports all three; the later
    // stages consume the prefetched matches. Any shortfall falls back
    // to per-stage execution with unchanged semantics.
    use crate::tree_sitter_query::loader::QueryType;
    let combined = components.entity_extractor.execute_query_types(
        tree,
        context.source(),
        &language,
        &[
            QueryType::Entity,
            QueryType::ControlFlow,
            QueryType::Behavior,
        ],
    );
    if let Ok(groups) = combined {
        let mut entity_matches = None;
        let mut control_matches = None;
        let mut behavior_matches = None;
        for (qt, ms) in groups {
            match qt {
                QueryType::Entity => entity_matches = Some(ms),
                QueryType::ControlFlow => control_matches = Some(ms),
                QueryType::Behavior => behavior_matches = Some(ms),
                _ => {}
            }
        }
        if let (Some(em), Some(cm), Some(bm)) = (entity_matches, control_matches, behavior_matches)
        {
            context.entities = components
                .entity_extractor
                .extract_with_matches(&em, tree, context.source(), &language)
                .map_err(|e| {
                    ParseError::ast_parsing(format!(
                        "Entity extraction failed for file '{}': {}",
                        context.file_path(),
                        e
                    ))
                })?;
            context.prefetched_control_matches = Some(cm);
            context.prefetched_behavior_matches = Some(bm);
            return Ok(());
        }
    }

    context.entities = components
        .entity_extractor
        .extract(tree, context.source(), &language)
        .map_err(|e| {
            ParseError::ast_parsing(format!(
                "Entity extraction failed for file '{}': {}",
                context.file_path(),
                e
            ))
        })?;
    Ok(())
}

fn control_flow_extraction(
    context: &mut ParseContext,
    components: &mut Components,
) -> Result<(), ParseError> {
    let language = *context
        .language()
        .ok_or_else(|| ParseError::ast_parsing("Language not detected".to_string()))?;

    let tree = context
        .tree
        .as_ref()
        .ok_or_else(|| ParseError::ast_parsing("AST tree not available".to_string()))?;

    let entities = std::mem::take(&mut context.entities);
    let mut control_flow = std::mem::take(&mut context.control_flow);
    let result = if let Some(matches) = context.prefetched_control_matches.take() {
        components.control_flow_extractor.extract_with_matches(
            &matches,
            tree,
            &context.input.source,
            &language,
            &entities,
            &mut control_flow,
        )
    } else {
        components.control_flow_extractor.extract(
            tree,
            &context.input.source,
            &language,
            &entities,
            &mut control_flow,
        )
    };
    context.entities = entities;
    context.control_flow = control_flow;
    result.map_err(|e| {
        ParseError::ast_parsing(format!(
            "Control-flow extraction failed for file '{}': {}",
            context.file_path(),
            e
        ))
    })?;

    Ok(())
}

fn behavior_extraction(
    context: &mut ParseContext,
    components: &mut Components,
) -> Result<(), ParseError> {
    let language = *context
        .language()
        .ok_or_else(|| ParseError::ast_parsing("Language not detected".to_string()))?;

    let tree = context
        .tree
        .as_ref()
        .ok_or_else(|| ParseError::ast_parsing("AST tree not available".to_string()))?;

    let entities = std::mem::take(&mut context.entities);
    let mut behavior = std::mem::take(&mut context.behavior);
    let result = if let Some(matches) = context.prefetched_behavior_matches.take() {
        components.behavior_extractor.extract_with_matches(
            &matches,
            tree,
            &context.input.source,
            &language,
            &entities,
            &mut behavior,
        )
    } else {
        components.behavior_extractor.extract(
            tree,
            &context.input.source,
            &language,
            &entities,
            &mut behavior,
        )
    };
    context.entities = entities;
    context.behavior = behavior;
    result.map_err(|e| {
        ParseError::ast_parsing(format!(
            "Behavior extraction failed for file '{}': {}",
            context.file_path(),
            e
        ))
    })?;

    Ok(())
}

fn doc_comment_processing(
    context: &mut ParseContext,
    components: &mut Components,
) -> Result<(), ParseError> {
    let language = context
        .language()
        .cloned()
        .ok_or_else(|| ParseError::ast_parsing("Language not detected".to_string()))?;

    let tree = context
        .tree
        .as_ref()
        .ok_or_else(|| ParseError::ast_parsing("AST tree not available".to_string()))?;

    let mut entities = std::mem::take(&mut context.entities);
    let mut behavior = std::mem::take(&mut context.behavior);

    let result = components.comment_processor.process_with_span(
        tree,
        &context.input.source,
        &language,
        &mut entities,
        &mut behavior,
    );
    context.entities = entities;
    context.behavior = behavior;
    let file_doc = result.map_err(|e| {
        ParseError::ast_parsing(format!(
            "Comment processing failed for file '{}': {}",
            context.file_path(),
            e
        ))
    })?;
    context.file_doc_comment = file_doc.as_ref().map(|doc| doc.text.clone());
    context.file_doc_span = file_doc.map(|doc| doc.span);
    Ok(())
}

fn relation_extraction(
    context: &mut ParseContext,
    components: &mut Components,
) -> Result<(), ParseError> {
    let language = context
        .language()
        .cloned()
        .ok_or_else(|| ParseError::ast_parsing("Language not detected".to_string()))?;

    let tree = context
        .tree
        .as_ref()
        .ok_or_else(|| ParseError::ast_parsing("AST tree not available".to_string()))?;

    let entities = std::mem::take(&mut context.entities);
    let result = components.relation_extractor.extract(
        tree,
        &context.input.source,
        &language,
        &entities,
        None,
    );
    context.entities = entities;
    let relations = result.map_err(|e| {
        ParseError::ast_parsing(format!(
            "Relation extraction failed for file '{}': {}",
            context.file_path(),
            e
        ))
    })?;

    context.relations = relations;
    Ok(())
}

fn structural_extraction(
    context: &mut ParseContext,
    components: &mut Components,
) -> Result<(), ParseError> {
    stages::structural::run(context, components)
}

fn post_processing(
    context: &mut ParseContext,
    components: &mut Components,
) -> Result<(), ParseError> {
    stages::post_processing::run(context, components)
}
