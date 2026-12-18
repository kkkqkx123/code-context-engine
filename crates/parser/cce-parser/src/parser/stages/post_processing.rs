use crate::parser::components::Components;
use crate::parser::context::ParseContext;
use crate::parser::extractor::MacroBodyExtractor;
use crate::parser::helpers;
use cce_types::ParseError;

/// Post-processing: symbol table, imports/exports, embedded blocks.
pub(crate) fn run(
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

    // Parse embedded blocks if applicable
    if language.has_embedded_blocks() {
        let embedded_result = helpers::parse_embedded_blocks(
            tree,
            context.source(),
            &language,
            &context.entities,
            &mut components.embedded_parser,
        )?;

        context.embedded_blocks = embedded_result.blocks;
        context.block_entities = embedded_result.entities;
        context.block_relations = embedded_result.relations;
    }

    // Build symbol table (after all entities are collected). Block
    // entities are moved into the main entity list here (in the same
    // order the result builder would merge them), avoiding a deep
    // clone of both lists.
    let mut all_entities = std::mem::take(&mut context.entities);
    all_entities.extend(std::mem::take(&mut context.block_entities));

    context.local_symbols = helpers::build_symbol_table(&all_entities);

    // Extract macro body facts (Rust only, runs after entity extraction)
    let macro_result = if MacroBodyExtractor::supports_language(&language) {
        components.macro_body_extractor.extract(
            tree,
            &context.input.source,
            &language,
            &all_entities,
            &mut context.behavior,
        )
    } else {
        Ok(())
    };
    context.entities = all_entities;
    macro_result
        .map_err(|e| ParseError::ast_parsing(format!("Macro body extraction failed: {e}")))?;

    Ok(())
}
