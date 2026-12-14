use super::*;
use crate::aggregator::{EntityNlDocument, FileNlDocument};
use crate::summary_view::ExportSummaryView;
use cce_parser::grouper::GroupType;
use cce_parser::summary::FileSummary;
use cce_types::Span;
use cce_types::entity::EntityKind;
use cce_types::language::Language;

fn make_entity(name: &str, kind: EntityKind, modifiers: Vec<String>) -> EntityNlDocument {
    EntityNlDocument::new(
        name.to_string(),
        kind,
        modifiers,
        String::new(),
        Span::from_lines(1, 2),
        GroupType::Standalone,
    )
}

#[test]
fn test_format_summary_keeps_all_entities_and_kinds() {
    let formatter = MarkdownFormatter::new();
    let mut doc = FileNlDocument::new("src/lib.rs".into(), Language::Rust);
    doc.summary = Some(ExportSummaryView::from(
        FileSummary::new("src/lib.rs")
            .with_entities(vec![
                "new".into(),
                "with_value".into(),
                "is_initialized".into(),
                "initialize".into(),
                "wait".into(),
            ])
            .with_line_count(415),
    ));
    doc.entities = vec![
        make_entity(
            "new",
            EntityKind::Function,
            vec!["pub".into(), "const".into()],
        ),
        make_entity(
            "with_value",
            EntityKind::Function,
            vec!["pub".into(), "const".into()],
        ),
        make_entity("is_initialized", EntityKind::Function, vec!["pub".into()]),
        make_entity("initialize", EntityKind::Function, vec!["pub".into()]),
        make_entity("wait", EntityKind::Function, vec!["pub".into()]),
    ];

    let output = formatter.format(&doc).expect("formatter should succeed");

    assert!(output.contains("summary: entities:"));
    assert!(output.contains("`const function new`"));
    assert!(output.contains("`const function with_value`"));
    assert!(output.contains("`function is_initialized`"));
    assert!(output.contains("415 lines"));
    assert!(!output.contains("... ("));
}

#[test]
fn test_format_summary_falls_back_to_type_parameter_label() {
    let formatter = MarkdownFormatter::new();
    let mut doc = FileNlDocument::new("src/lib.rs".into(), Language::Rust);
    doc.summary = Some(ExportSummaryView::from(
        FileSummary::new("src/lib.rs")
            .with_entities(vec!["T".into()])
            .with_line_count(12),
    ));

    let output = formatter.format(&doc).expect("formatter should succeed");

    assert!(output.contains("`type parameter T`"));
    assert!(!output.contains("`T`"));
}

#[test]
fn test_format_modifiers_filters_low_signal_entries() {
    let modifiers = vec![
        "pub".to_string(),
        "inline".to_string(),
        "async".to_string(),
        "unsafe".to_string(),
    ];

    assert_eq!(
        MarkdownFormatter::format_modifiers(&modifiers),
        "async unsafe "
    );
}
