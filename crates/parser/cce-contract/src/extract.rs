//! Language dispatch for semantic extraction.

pub mod java;
pub mod mybatis;
pub mod typescript;

use crate::facts::{FactBatch, SemanticConfig, SemanticFact};

/// Extract facts for one file.
///
/// Unknown languages return an empty list: the index pipeline treats this as
/// "no semantic facts", never as an error.
pub fn extract_file(
    file: &str,
    language: &str,
    source: &str,
    config: &SemanticConfig,
) -> Vec<SemanticFact> {
    let mut batch = FactBatch::new(file, config.max_facts_per_file);
    match normalize_language(language) {
        "java" | "kotlin" => java::extract(source, file, config, &mut batch),
        "xml" => {
            if is_mybatis_mapper(source) {
                mybatis::extract(source, file, &mut batch);
            }
        }
        "typescript" | "javascript" | "vue" | "svelte" => {
            typescript::extract(source, file, &mut batch);
        }
        _ => {}
    }
    batch.finish()
}

/// Map a path or language label to a canonical extractor label.
pub fn normalize_language(raw: &str) -> &'static str {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("java") {
        "java"
    } else if lower.contains("kotlin") || lower.ends_with(".kt") {
        "kotlin"
    } else if lower.ends_with(".xml") || lower == "xml" {
        "xml"
    } else if lower == "typescript"
        || lower == "ts"
        || lower == "tsx"
        || lower.ends_with(".ts")
        || lower.ends_with(".tsx")
    {
        "typescript"
    } else if lower == "vue" || lower.ends_with(".vue") {
        "vue"
    } else if lower == "svelte" || lower.ends_with(".svelte") {
        "svelte"
    } else if lower == "javascript"
        || lower == "js"
        || lower == "jsx"
        || lower.ends_with(".js")
        || lower.ends_with(".jsx")
    {
        "javascript"
    } else {
        "unknown"
    }
}

/// Cheap discriminator for mapper XML. A full XML parse is unnecessary for the
/// fact layer; the resolver only consumes statements it can see.
pub fn is_mybatis_mapper(source: &str) -> bool {
    source.contains("<mapper") && source.contains("namespace")
}
