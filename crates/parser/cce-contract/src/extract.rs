//! Language dispatch for semantic extraction.

pub mod java;
pub mod mybatis;
pub mod typescript;

use crate::facts::{FactBatch, SemanticConfig, SemanticFact};

/// Extract facts for one file.
///
/// `language` is the label reported by the scanner; the file path is only used
/// as a fallback when the label is unknown, so a mislabelled file never feeds a
/// foreign extractor. Unknown languages return an empty list: the index
/// pipeline treats this as "no semantic facts", never as an error.
pub fn extract_file(
    file: &str,
    language: &str,
    source: &str,
    config: &SemanticConfig,
) -> Vec<SemanticFact> {
    let mut batch = FactBatch::new(file, config.max_facts_per_file);
    let canonical = match normalize_language(language) {
        "unknown" => normalize_language(file),
        known => known,
    };
    match canonical {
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

/// Map a language label or file path to a canonical extractor label.
///
/// Exact labels win over substrings: `javascript` must never be dispatched to
/// the Java extractor just because it starts with `java`.
pub fn normalize_language(raw: &str) -> &'static str {
    let lower = raw.trim().to_ascii_lowercase();
    match lower.as_str() {
        "java" => "java",
        "kotlin" | "kts" => "kotlin",
        "xml" => "xml",
        "typescript" | "ts" => "typescript",
        "tsx" => "typescript",
        "javascript" | "js" => "javascript",
        "jsx" => "javascript",
        "vue" => "vue",
        "svelte" => "svelte",
        _ => language_from_extension(&lower),
    }
}

fn language_from_extension(lower: &str) -> &'static str {
    if lower.ends_with(".java") {
        "java"
    } else if lower.ends_with(".kt") || lower.ends_with(".kts") {
        "kotlin"
    } else if lower.ends_with(".xml") {
        "xml"
    } else if lower.ends_with(".ts") || lower.ends_with(".tsx") {
        "typescript"
    } else if lower.ends_with(".js")
        || lower.ends_with(".jsx")
        || lower.ends_with(".mjs")
        || lower.ends_with(".cjs")
    {
        "javascript"
    } else if lower.ends_with(".vue") {
        "vue"
    } else if lower.ends_with(".svelte") {
        "svelte"
    } else {
        "unknown"
    }
}

/// Cheap discriminator for mapper XML. A full XML parse is unnecessary for the
/// fact layer; the resolver only consumes statements it can see.
pub fn is_mybatis_mapper(source: &str) -> bool {
    source.contains("<mapper") && source.contains("namespace")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_labels_are_not_matched_by_substring() {
        assert_eq!(normalize_language("JavaScript"), "javascript");
        assert_eq!(normalize_language("TypeScript"), "typescript");
        assert_eq!(normalize_language("Java"), "java");
        assert_eq!(normalize_language("Kotlin"), "kotlin");
        assert_eq!(normalize_language("Vue"), "vue");
        assert_eq!(normalize_language("XML"), "xml");
        assert_eq!(normalize_language("Ruby"), "unknown");
    }

    #[test]
    fn paths_fall_back_to_the_extension() {
        assert_eq!(normalize_language("src/main/java/A.java"), "java");
        assert_eq!(normalize_language("web/src/api/order.ts"), "typescript");
        assert_eq!(normalize_language("web/src/java/api.js"), "javascript");
        assert_eq!(normalize_language("mapper/Order.xml"), "xml");
        assert_eq!(normalize_language("README.md"), "unknown");
    }

    #[test]
    fn unknown_label_uses_the_path_instead_of_a_foreign_extractor() {
        let source = r#"
export interface OrderRespVO {
  id: number
}
"#;
        let facts = extract_file(
            "web/src/java/api.ts",
            "Custom(7)",
            source,
            &SemanticConfig::default(),
        );
        assert!(
            facts
                .iter()
                .any(|fact| matches!(&fact.payload, crate::facts::FactPayload::Type(item) if item.name == "OrderRespVO"))
        );
    }
}
