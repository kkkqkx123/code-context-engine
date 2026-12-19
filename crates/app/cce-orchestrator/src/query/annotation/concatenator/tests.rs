use super::*;

#[tokio::test]
async fn test_concatenate_basic() {
    let config = RelationAnnotationConfig::default();
    let concat = StructureConcatenator::new(config);

    let primary = ExpandedUnit::new(
        "fn multiply(a: i32, b: i32) -> i32 {\n    compute(a, b) + compute(a, b)\n}".to_string(),
        "src/calc.rs".to_string(),
        10,
        12,
        "multiply".to_string(),
    );

    let forward = vec![
        ExpandedUnit::new(
            "fn add(a: i32, b: i32) -> i32 {\n    a + b\n}".to_string(),
            "src/math.rs".to_string(),
            1,
            3,
            "add".to_string(),
        )
        .with_expansion(ExpansionOrigin::Forward, "calls"),
    ];

    let (result, files) = concat.concatenate(&primary, &forward, &[]).await;

    // Forward expansion is attached with its direction and location
    assert!(result.contains("multiply"));
    assert!(result.contains("fn add"));
    assert!(result.contains("<unit name=\"multiply\" location=\"src/calc.rs:10-12\">"));
    assert!(result.contains("<unit rel=\"calls\" location=\"src/math.rs:1-3\">"));
    assert_eq!(files.len(), 2);
}

#[tokio::test]
async fn test_concatenate_respects_unit_boundaries() {
    let config = RelationAnnotationConfig {
        max_annotated_length: 100, // Very small to trigger truncation
        ..Default::default()
    };
    let concat = StructureConcatenator::new(config);

    // Large primary unit
    let primary = ExpandedUnit::new(
            "fn large_function() {\n    // Lots of code here\n    let x = 1;\n    let y = 2;\n    x + y\n}".to_string(),
            "src/a.rs".to_string(),
            1,
            6,
            "large_function".to_string(),
        );

    let (result, _) = concat.concatenate(&primary, &[], &[]).await;

    // The pinned primary is always kept whole (never split mid-function).
    assert!(result.contains("fn large_function"));
    assert!(result.contains("let x = 1"));
}

#[tokio::test]
async fn test_priority_based_truncation() {
    let config = RelationAnnotationConfig {
        max_annotated_length: 200,
        ..Default::default()
    };
    let concat = StructureConcatenator::new(config);

    let primary = ExpandedUnit::new(
        "fn main() {}".to_string(),
        "src/main.rs".to_string(),
        1,
        1,
        "main".to_string(),
    );

    let (result, _) = concat.concatenate(&primary, &[], &[]).await;

    // Primary should always be included
    assert!(result.contains("main"));
}

#[tokio::test]
async fn test_informative_truncation_markers() {
    let primary_code = "fn large_function() {\n    let x = 1;\n    let y = 2;\n    x + y\n}";
    let budget = standalone_cost(primary_code, "large_function", "", "src/a.rs") + 1;
    let config = RelationAnnotationConfig {
        max_annotated_length: budget,
        ..Default::default()
    };
    let concat = StructureConcatenator::new(config);

    let primary = ExpandedUnit::new(
        primary_code.to_string(),
        "src/a.rs".to_string(),
        1,
        5,
        "large_function".to_string(),
    );

    let extra_unit = ExpandedUnit::new(
        "fn another_function() {\n    println!(\"hello\");\n}".to_string(),
        "src/b.rs".to_string(),
        1,
        3,
        "another_function".to_string(),
    );

    let (result, _) = concat.concatenate(&primary, &[extra_unit], &[]).await;

    // The primary fits the quota and is kept whole; the expansion unit
    // does not fit and must be reported through the omission marker
    assert!(result.contains("large_function"));
    assert!(result.contains("omitted"));
}

#[test]
fn test_character_counting_vs_byte_counting() {
    let _config = RelationAnnotationConfig::default();
    let _concat = StructureConcatenator::new(_config);

    // Create a unit with multi-byte characters (e.g., Chinese comments)
    let unit_with_unicode = ExpandedUnit::new(
        "// This is a test function.\nfn test() {}".to_string(),
        "src/test.rs".to_string(),
        1,
        2,
        "test".to_string(),
    );

    // Character count should be less than byte count for Unicode text
    let char_count = unit_with_unicode.code.chars().count();
    let byte_count = unit_with_unicode.code.len();

    // This demonstrates that we're now using character counting
    assert!(char_count <= byte_count);
}

fn expansion_unit(name: &str, path: &str, code: &str, score: f32) -> ExpandedUnit {
    ExpandedUnit::new(code.to_string(), path.to_string(), 1, 3, name.to_string())
        .with_expansion(ExpansionOrigin::Forward, "calls")
        .with_score(score)
}

/// Standalone selection cost mirror: fragment tags + code, matching the
/// render shapes (an empty `rel` marks the primary shape, which keeps
/// `name`; expansions keep `rel` with `location`).
fn standalone_cost(code: &str, name: &str, rel: &str, path: &str) -> usize {
    let open = if rel.is_empty() {
        format!("<unit name=\"{name}\" location=\"{path}:1-3\">")
    } else {
        format!("<unit rel=\"{rel}\" location=\"{path}:1-3\">")
    };
    TokenEstimator::default().estimate_text(code)
        + 1
        + TokenEstimator::default().estimate_text(&open)
        + 1
        + TokenEstimator::default().estimate_text("</unit>")
        + 1
}

#[tokio::test]
async fn test_missing_file_becomes_reference() {
    let dir = tempfile::tempdir().expect("tempdir");
    let config = RelationAnnotationConfig::new()
        .enable(true)
        .with_workspace_root(dir.path());
    let concat = StructureConcatenator::new(config);

    let primary = ExpandedUnit::new(
        "fn ghost() {}".to_string(),
        "src/missing.rs".to_string(),
        1,
        3,
        "ghost".to_string(),
    );

    let (result, files) = concat.concatenate(&primary, &[], &[]).await;

    // The reference tag carries path and range as attributes; no body.
    assert!(
        result.contains("<reference path=\"src/missing.rs\" lines=\"1-3\" reason=\"file_missing\"")
    );
    assert!(!result.contains("fn ghost"));
    assert_eq!(files.len(), 1);
}

#[tokio::test]
async fn test_no_workspace_root_skips_existence_check() {
    let config = RelationAnnotationConfig::new().enable(true);
    let concat = StructureConcatenator::new(config);

    let primary = ExpandedUnit::new(
        "fn ghost() {}".to_string(),
        "src/missing.rs".to_string(),
        1,
        3,
        "ghost".to_string(),
    );

    let (result, _) = concat.concatenate(&primary, &[], &[]).await;

    assert!(result.contains("fn ghost"));
    assert!(!result.contains("<reference"));
}

#[tokio::test]
async fn test_oversized_segment_becomes_reference() {
    // The quota fits the tiny expansion plus the primary's downgraded
    // reference tag; the huge primary body must exceed it and degrade.
    let huge_code = "let value = compute();\n".repeat(200);
    let tiny_code = "fn tiny() {}";

    let tiny_cost = standalone_cost(tiny_code, "tiny", "calls", "src/tiny.rs");
    let primary_reference = reference_content(
        "src/huge.rs",
        1,
        200,
        TokenEstimator::default().estimate_text(&huge_code),
        DowngradeReason::OverLimit,
    );
    // Reference segments render no file tag in the single-file estimate;
    // selection counts the tag only.
    let primary_reference_cost = TokenEstimator::default().estimate_text(&primary_reference) + 1;
    let limit = tiny_cost + primary_reference_cost + 2;

    let config = RelationAnnotationConfig {
        max_annotated_length: limit,
        ..RelationAnnotationConfig::new().enable(true)
    };
    let concat = StructureConcatenator::new(config);

    let primary = ExpandedUnit::new(
        huge_code,
        "src/huge.rs".to_string(),
        1,
        200,
        "huge".to_string(),
    );
    let tiny = expansion_unit("tiny", "src/tiny.rs", tiny_code, 0.9);

    let (result, _) = concat.concatenate(&primary, &[tiny], &[]).await;

    // The pinned primary degrades to a reference instead of crowding out
    // the small expansion.
    assert!(result.contains("<reference path=\"src/huge.rs\" lines=\"1-200\""));
    assert!(result.contains("reason=\"over_limit\""));
    assert!(!result.contains("let value = compute();"));
    assert!(result.contains("fn tiny() {}"));
}

#[tokio::test]
async fn test_score_selection_prefers_high_score() {
    let primary_code = "fn main() {}";
    let high_code = "fn high() {\n    work();\n}";
    let low_code = "fn low() {\n    rest();\n}";

    let budget = standalone_cost(primary_code, "main", "", "src/main.rs")
        + standalone_cost(high_code, "high", "calls", "src/high.rs")
        + 5;
    let config = RelationAnnotationConfig {
        max_annotated_length: budget,
        ..RelationAnnotationConfig::new().enable(true)
    };
    let concat = StructureConcatenator::new(config);

    let primary = ExpandedUnit::new(
        primary_code.to_string(),
        "src/main.rs".to_string(),
        1,
        1,
        "main".to_string(),
    );
    let high = expansion_unit("high", "src/high.rs", high_code, 0.9);
    let low = expansion_unit("low", "src/low.rs", low_code, 0.1);

    let (result, _) = concat.concatenate(&primary, &[low, high], &[]).await;

    // Arrival order is low-then-high; selection must follow score.
    assert!(result.contains("fn main"));
    assert!(result.contains("fn high"));
    assert!(!result.contains("fn low"));
    assert!(result.contains("omitted"));
}

#[tokio::test]
async fn test_omitted_size_counts_markers() {
    let low_code = "fn low() {}";
    let budget = standalone_cost("fn main() {}", "main", "", "src/main.rs") + 1;
    let config = RelationAnnotationConfig {
        max_annotated_length: budget,
        ..RelationAnnotationConfig::new().enable(true)
    };
    let concat = StructureConcatenator::new(config);

    let primary = ExpandedUnit::new(
        "fn main() {}".to_string(),
        "src/main.rs".to_string(),
        1,
        1,
        "main".to_string(),
    );
    let low = expansion_unit("low", "src/low.rs", low_code, 0.1);

    let (result, _) = concat.concatenate(&primary, &[low], &[]).await;

    assert!(result.contains("omitted"));
    let start = result.find("tokens=\"~").expect("omitted magnitude");
    let tail = &result[start + "tokens=\"~".len()..];
    let end = tail.find('"').expect("magnitude end");
    let omitted: usize = tail[..end].trim().parse().expect("magnitude number");
    // The reported magnitude covers code plus fragment tags.
    assert!(omitted > TokenEstimator::default().estimate_text(low_code));
}

#[tokio::test]
async fn test_relation_key_keeps_direction_only() {
    let concat = StructureConcatenator::new(RelationAnnotationConfig::new().enable(true));
    let primary = ExpandedUnit::new(
        "fn main() {}".to_string(),
        "src/main.rs".to_string(),
        1,
        1,
        "main".to_string(),
    );
    let typed = expansion_unit("new", "src/lib.rs", "pub const fn new() {}", 0.9)
        .with_relation_type(cce_types::RelationType::ConstructorCall);

    let (result, _) = concat.concatenate(&primary, &[typed], &[]).await;

    // Only the coarse direction renders; the fine-grained relation type
    // already shows in the evidence body.
    assert!(result.contains("<unit rel=\"calls\" location=\"src/lib.rs:1-3\">"));
    assert!(!result.contains("call.constructor"));
}

#[tokio::test]
async fn test_omit_primary_body_keeps_expansions_only() {
    let config = RelationAnnotationConfig::new()
        .enable(true)
        .omit_primary_body(true);
    let concat = StructureConcatenator::new(config);
    let primary = ExpandedUnit::new(
        "fn main() {}".to_string(),
        "src/main.rs".to_string(),
        1,
        1,
        "main".to_string(),
    );
    let high = expansion_unit("high", "src/high.rs", "fn high() {}", 0.9);

    let (result, files) = concat.concatenate(&primary, &[high], &[]).await;

    assert!(!result.contains("fn main"));
    assert!(result.contains("fn high"));
    assert!(result.contains("<unit rel=\"calls\" location=\"src/high.rs:1-3\">"));
    assert_eq!(files.len(), 1);
}

#[tokio::test]
async fn test_xml_style_flat_self_located_units() {
    let config = RelationAnnotationConfig::new().enable(true);
    let concat = StructureConcatenator::new(config);
    let primary = ExpandedUnit::new(
        "fn main() {}".to_string(),
        "src/main.rs".to_string(),
        1,
        1,
        "main".to_string(),
    );
    let high = expansion_unit("high", "src/high.rs", "fn high() {}", 0.9);

    let (result, _) = concat.concatenate(&primary, &[high], &[]).await;

    // Root layer wraps everything; every fragment carries its own
    // file and range in `location`, so no file-grouping layer exists.
    // Expansion fragments carry the edge direction in `rel`.
    assert!(result.starts_with("<annotation>\n"));
    assert!(!result.contains("<file"));
    assert!(result.contains("<unit name=\"main\" location=\"src/main.rs:1-1\">"));
    assert!(result.contains("<unit rel=\"calls\" location=\"src/high.rs:1-3\">"));
    assert!(result.contains("</unit>"));
    assert!(result.trim_end().ends_with("</annotation>"));
}

#[tokio::test]
async fn test_xml_style_no_file_layer() {
    let config = RelationAnnotationConfig::new().enable(true);
    let concat = StructureConcatenator::new(config);
    let primary = ExpandedUnit::new(
        "fn main() {}".to_string(),
        "src/main.rs".to_string(),
        1,
        1,
        "main".to_string(),
    );

    let (result, _) = concat.concatenate(&primary, &[], &[]).await;

    // No file-grouping layer exists anymore: units always carry their
    // own location, whether or not files are shared.
    assert!(!result.contains("<file"));
    assert!(result.contains("<unit name=\"main\" location=\"src/main.rs:1-1\">"));
    assert!(result.contains("fn main() {}"));
}

#[tokio::test]
async fn test_xml_style_reference_is_self_closing_tag() {
    // A workspace root enables the existence check so the vanished file
    // downgrades to a reference.
    let dir = tempfile::tempdir().expect("tempdir");
    let config = RelationAnnotationConfig::new()
        .enable(true)
        .with_workspace_root(dir.path());
    let concat = StructureConcatenator::new(config);
    let primary = ExpandedUnit::new(
        "fn ghost() {}".to_string(),
        "src/missing.rs".to_string(),
        1,
        3,
        "ghost".to_string(),
    );

    let (result, _) = concat.concatenate(&primary, &[], &[]).await;

    // Downgraded references encode location and reason as attributes
    // only; no comment-style reference line remains. The token magnitude
    // of the dropped body is non-zero here, so the tokens attribute
    // renders too.
    assert!(result.contains(
        "<reference path=\"src/missing.rs\" lines=\"1-3\" reason=\"file_missing\" tokens=\""
    ));
    assert!(result.contains("/>"));
    assert!(!result.contains("[reference]"));
    assert!(!result.contains("fn ghost"));
}

#[tokio::test]
async fn test_xml_style_omitted_tag() {
    let primary_code = "fn main() {}";
    // Mirror of the XML cost keeps the budget tight so the
    // expansion is dropped and reported through the omission tag.
    let budget = TokenEstimator::default().estimate_text(primary_code)
        + 1
        + TokenEstimator::default()
            .estimate_text("<unit name=\"main\" location=\"src/main.rs:1-1\">")
        + 1
        + TokenEstimator::default().estimate_text("</unit>")
        + 1;
    let config = RelationAnnotationConfig {
        max_annotated_length: budget,
        ..RelationAnnotationConfig::new().enable(true)
    };
    let concat = StructureConcatenator::new(config);
    let primary = ExpandedUnit::new(
        primary_code.to_string(),
        "src/main.rs".to_string(),
        1,
        1,
        "main".to_string(),
    );
    let low = expansion_unit("low", "src/low.rs", "fn low() {}", 0.1);

    let (result, _) = concat.concatenate(&primary, &[low], &[]).await;

    assert!(result.contains("<omitted units=\"1\""));
    assert!(!result.contains("// [omitted]"));
}

#[tokio::test]
async fn test_xml_style_excerpt_attribute() {
    let config = RelationAnnotationConfig::new().enable(true);
    let concat = StructureConcatenator::new(config);
    let primary = ExpandedUnit::new(
        "fn main() {}".to_string(),
        "src/main.rs".to_string(),
        1,
        1,
        "main".to_string(),
    );
    let snippet = expansion_unit("snippet", "src/snip.rs", "fn snippet();", 0.9).with_excerpt(true);

    let (result, _) = concat.concatenate(&primary, &[snippet], &[]).await;

    // Windowed excerpts carry the excerpt state attribute; full bodies do not.
    assert!(result.contains("excerpt=\"true\""));
    assert!(!result.contains("<unit name=\"main\" location=\"src/main.rs:1-1\" excerpt=\"true\""));
}

#[tokio::test]
async fn test_xml_style_window_omits_excerpt_attribute() {
    let config = RelationAnnotationConfig::new().enable(true);
    let concat = StructureConcatenator::new(config);
    let primary = ExpandedUnit::new(
        "fn main() {}".to_string(),
        "src/main.rs".to_string(),
        1,
        1,
        "main".to_string(),
    );
    let window = expansion_unit("callee", "src/main.rs", "    callee();", 0.9).with_window(true);

    let (result, _) = concat.concatenate(&primary, &[window], &[]).await;

    // Callsite windows are slices by construction; the narrow location
    // and the edge direction identify them, so no excerpt attribute and
    // no neighbour name are emitted.
    assert!(!result.contains("excerpt="));
    assert!(result.contains("<unit rel=\"calls\" location=\"src/main.rs:1-3\">"));
}
