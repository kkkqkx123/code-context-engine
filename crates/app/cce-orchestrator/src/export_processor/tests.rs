use super::*;
use crate::export::export_fingerprint::compute_render_fingerprint;
use crate::operation::OperationType;
use cce_parser::summary::FileSummary;

fn test_processor(root: &std::path::Path) -> NlDocumentUpdateProcessor {
    let config = cce_export::ExportConfig::new(root.to_path_buf(), 1);
    let exporter = Arc::new(NlDocumentExporter::new(config));
    NlDocumentUpdateProcessor::new(exporter)
}

fn export_view_from_summary(summary: &FileSummary) -> ExportSummaryView {
    ExportSummaryView::from(summary)
}

fn test_context() -> OperationContext {
    OperationContext::new(1, "test-operation".to_string(), OperationType::HotUpdate, 0)
}

async fn compute_fingerprint_for_test(
    processor: &NlDocumentUpdateProcessor,
    source: &str,
    summary: Option<&ExportSummaryView>,
) -> String {
    let exporter = processor.exporter().await;
    let export_config = exporter.config().clone();
    let ast_to_nl_config = processor.ast_to_nl_config.read().await.clone();
    compute_render_fingerprint(
        &exporter,
        source,
        summary,
        &export_config,
        &ast_to_nl_config,
        &processor.grouper_fingerprint,
        current_relation_epoch(&processor.metadata_store, processor.project_id).await,
    )
    .await
}

#[test]
fn test_processor_name() {
    let config = cce_export::ExportConfig::default();
    let exporter = Arc::new(NlDocumentExporter::new(config));
    let processor = NlDocumentUpdateProcessor::new(exporter);

    assert_eq!(processor.name(), "nl_document");
}

#[test]
fn test_processor_enabled() {
    let config = cce_export::ExportConfig::default();
    let exporter = Arc::new(NlDocumentExporter::new(config));
    let processor = NlDocumentUpdateProcessor::new(exporter);

    assert!(processor.is_enabled());

    let processor_disabled = processor.with_enabled(false);
    assert!(!processor_disabled.is_enabled());
}

#[test]
fn test_processor_supports_config_reload() {
    let config = cce_export::ExportConfig::default();
    let exporter = Arc::new(NlDocumentExporter::new(config));
    let processor = NlDocumentUpdateProcessor::new(exporter);

    assert!(processor.supports_config_reload());
}

fn sample_parse_result(source: &str, summary: Option<FileSummary>) -> ParseResultWithChanges {
    let parsed =
        cce_types::ParsedFile::new(cce_types::Language::Rust, "src/main.rs".to_string(), source);
    ParseResultWithChanges::new(
        PathBuf::from("src/main.rs"),
        parsed,
        crate::hot_update::FileChangeType::Modified,
        false,
    )
    .with_file_summary(summary)
}

fn distinct_summaries() -> (FileSummary, FileSummary) {
    let mut a = FileSummary {
        file_path: "src/main.rs".to_string(),
        language: "rust".to_string(),
        summary_text: "summarizes the module".to_string(),
        ..Default::default()
    };
    let mut b = a.clone();
    b.summary_text = "a different summary".to_string();
    a.main_entities.push("run".to_string());
    (a, b)
}

#[tokio::test]
async fn test_resume_skip_requires_matching_render_fingerprint() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let processor = test_processor(tmp.path());
    let source = "fn run() {}";

    let expected = compute_fingerprint_for_test(&processor, source, None).await;

    let matching = sample_parse_result(source, None)
        .with_already_exported()
        .with_stored_render_fingerprint(Some(expected.clone()));
    assert!(
        processor.should_skip_export(&matching).await,
        "matching render fingerprint must allow skipping"
    );

    let drifted = sample_parse_result(source, None)
        .with_already_exported()
        .with_stored_render_fingerprint(Some("drifted".to_string()));
    assert!(
        !processor.should_skip_export(&drifted).await,
        "drifted render fingerprint must force a re-export"
    );

    let legacy = sample_parse_result(source, None).with_already_exported();
    assert!(
        !processor.should_skip_export(&legacy).await,
        "missing stored render fingerprint must force a re-export"
    );
}

#[tokio::test]
async fn test_resume_summary_drift_forces_re_export() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let processor = test_processor(tmp.path());
    let source = "fn run() {}";
    let (summary_a, summary_b) = distinct_summaries();

    let view_a = export_view_from_summary(&summary_a);
    let view_b = export_view_from_summary(&summary_b);
    let fp_a = compute_fingerprint_for_test(&processor, source, Some(&view_a)).await;
    let fp_b = compute_fingerprint_for_test(&processor, source, Some(&view_b)).await;
    assert_ne!(
        fp_a, fp_b,
        "summary content drift must change the fingerprint"
    );

    let stored_for_a = sample_parse_result(source, Some(summary_a.clone()))
        .with_already_exported()
        .with_stored_render_fingerprint(Some(fp_a.clone()));
    assert!(processor.should_skip_export(&stored_for_a).await);

    let regenerated = sample_parse_result(source, Some(summary_b))
        .with_already_exported()
        .with_stored_render_fingerprint(Some(fp_a));
    assert!(
        !processor.should_skip_export(&regenerated).await,
        "regenerated summary must force a re-export"
    );
}

#[tokio::test]
async fn test_resume_render_fingerprint_changes_with_configs() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let source = "fn run() {}";

    let base = test_processor(tmp.path());
    let fp_base = compute_fingerprint_for_test(&base, source, None).await;

    let mut grouper = cce_config::NestProcessorConfig::default();
    grouper.small_class_threshold += 1;
    let exporter = Arc::new(NlDocumentExporter::new(cce_export::ExportConfig::new(
        tmp.path().to_path_buf(),
        1,
    )));
    let configured =
        NlDocumentUpdateProcessor::from_config(exporter, &cce_config::AstToNlConfig::default())
            .with_render_inputs(cce_export::config_fingerprint(&grouper), String::new());
    let fp_configured = compute_fingerprint_for_test(&configured, source, None).await;
    assert_ne!(
        fp_base, fp_configured,
        "grouper configuration drift must change the fingerprint"
    );
}

#[tokio::test]
async fn test_renders_groups_from_parsed_file_without_parse_time_groups() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let root = tmp.path();
    let processor = test_processor(root);

    let mut coordinator = cce_parser::parser::ParseCoordinator::new();
    let parsed = coordinator
        .parse(
            "src/main.rs",
            "fn run_app() {\n    println!(\"started\");\n}\n",
        )
        .expect("rust source parses");
    assert!(!parsed.entities.is_empty(), "fixture must yield entities");
    let mut batch = BatchChangeResult::new();
    batch.add_parse_result(ParseResultWithChanges::new(
        PathBuf::from("src/main.rs"),
        parsed,
        crate::hot_update::FileChangeType::Modified,
        false,
    ));

    processor
        .prepare_operation(&test_context())
        .await
        .expect("prepare");
    let outcome = processor
        .process_operation(&test_context(), &mut batch)
        .await
        .expect("process");
    processor
        .commit_operation(&test_context())
        .await
        .expect("commit");

    assert_eq!(
        outcome.success_files.len(),
        1,
        "the changed file must be exported"
    );
    let doc = root.join(".cce/nl_docs/src/main.rs.md");
    assert!(doc.exists(), "rendered document must exist on disk");
    let content = std::fs::read_to_string(&doc).expect("read rendered document");
    assert!(
        content.contains("run_app"),
        "document must be rendered from the parsed entities"
    );

    let placeholder = cce_types::entity::ParsedFile::new(
        cce_types::Language::Unknown,
        "docs/README.md".to_string(),
        "# guide",
    );
    let mut batch = BatchChangeResult::new();
    batch.add_parse_result(ParseResultWithChanges::new(
        PathBuf::from("docs/README.md"),
        placeholder,
        crate::hot_update::FileChangeType::Modified,
        false,
    ));
    processor
        .prepare_operation(&test_context())
        .await
        .expect("prepare");
    let outcome = processor
        .process_operation(&test_context(), &mut batch)
        .await
        .expect("process document placeholder");
    assert_eq!(
        outcome.success_files.len(),
        1,
        "document files export nothing but must not fail"
    );
}

#[tokio::test]
async fn test_commit_writes_staged_document() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let root = tmp.path();
    let processor = test_processor(root);

    processor
        .prepare_operation(&test_context())
        .await
        .expect("prepare");
    let write = export_staging::make_staged_write(
        &*processor.exporter().await,
        "src/main.rs",
        "# src/main.rs\n\nfn run()".to_string(),
        "fp".to_string(),
    )
    .await
    .expect("staged write");
    {
        let mut staging = processor.staging.lock().await;
        staging.writes.push(write);
    }

    processor
        .commit_operation(&test_context())
        .await
        .expect("commit");

    let output = root.join(".cce/nl_docs/src/main.rs.md");
    assert!(output.exists(), "committed document should exist");
    let content = std::fs::read_to_string(&output).expect("read document");
    assert!(content.contains("fn run()"));
}

#[tokio::test]
async fn test_abort_removes_new_document() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let root = tmp.path();
    let processor = test_processor(root);

    processor
        .prepare_operation(&test_context())
        .await
        .expect("prepare");
    let write = export_staging::make_staged_write(
        &*processor.exporter().await,
        "src/new.rs",
        "# src/new.rs\n\nnew".to_string(),
        "fp".to_string(),
    )
    .await
    .expect("staged write");
    {
        let mut staging = processor.staging.lock().await;
        staging.writes.push(write);
    }

    processor
        .commit_operation(&test_context())
        .await
        .expect("commit");
    let output = root.join(".cce/nl_docs/src/new.rs.md");
    assert!(output.exists());

    processor
        .abort_operation(&test_context(), "test abort")
        .await
        .expect("abort");
    assert!(!output.exists(), "aborted new document must be removed");
}

#[tokio::test]
async fn test_abort_restores_backed_up_document() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let root = tmp.path();
    let output = root.join(".cce/nl_docs/src/main.rs.md");
    std::fs::create_dir_all(output.parent().expect("parent")).expect("create dirs");
    std::fs::write(&output, "old content").expect("pre-write old document");

    let processor = test_processor(root);

    processor
        .prepare_operation(&test_context())
        .await
        .expect("prepare");
    let write = export_staging::make_staged_write(
        &*processor.exporter().await,
        "src/main.rs",
        "new content".to_string(),
        "fp".to_string(),
    )
    .await
    .expect("staged write");
    {
        let mut staging = processor.staging.lock().await;
        staging.writes.push(write);
    }

    processor
        .commit_operation(&test_context())
        .await
        .expect("commit");
    assert_eq!(
        std::fs::read_to_string(&output).expect("read new"),
        "new content"
    );

    processor
        .abort_operation(&test_context(), "test abort")
        .await
        .expect("abort");
    assert_eq!(
        std::fs::read_to_string(&output).expect("read restored"),
        "old content",
        "aborted modification must restore the previous document"
    );
}

#[tokio::test]
async fn test_abort_restores_deleted_document() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let root = tmp.path();
    let output = root.join(".cce/nl_docs/src/old.rs.md");
    std::fs::create_dir_all(output.parent().expect("parent")).expect("create dirs");
    std::fs::write(&output, "old content").expect("pre-write old document");

    let processor = test_processor(root);

    processor
        .prepare_operation(&test_context())
        .await
        .expect("prepare");
    {
        let mut staging = processor.staging.lock().await;
        staging.deletions.push(output.clone());
    }

    processor
        .commit_operation(&test_context())
        .await
        .expect("commit");
    assert!(
        !output.exists(),
        "committed deletion should remove the document"
    );

    processor
        .abort_operation(&test_context(), "test abort")
        .await
        .expect("abort");
    assert_eq!(
        std::fs::read_to_string(&output).expect("read restored"),
        "old content",
        "aborted deletion must restore the previous document"
    );
}

#[test]
fn test_include_summary_gates_metadata_section() {
    use cce_parser::ast_to_nl::chunker::ChunkPath;
    use cce_types::ast_to_nl::chunked::{ChunkMetadata, ChunkedResult};
    use cce_types::entity::EntityKind;
    use cce_types::language::Language;

    let tmp = tempfile::tempdir().expect("temp dir");
    let root = tmp.path();

    let mut chunk = ChunkedResult::new("c1".into(), "g1".into(), ChunkPath::Embedding, 0, 1);
    chunk.text = "run function. Starts the application.".to_string();
    chunk.metadata = ChunkMetadata::for_code(
        "src/lib.rs".to_string(),
        cce_types::Span::from_lines(1, 2),
        Language::Rust,
        cce_types::ast_to_nl::chunked::CodeSpecificMetadata {
            entity_kind: EntityKind::Function,
            modifiers: vec![],
            split_reason: Default::default(),
            content_entity_ids: vec![],
            content_entity_names: vec![],
            content_entity_kinds: vec![],
            context_entity_ids: vec![],
            overlap_entities: vec![],
            has_overlap: false,
            is_fragment: false,
            fragment_index: None,
            total_fragments: None,
            original_entity_id: None,
            pattern_info: None,
        },
    );
    let chunks = vec![chunk];

    let summary = export_view_from_summary(
        &FileSummary::new("src/lib.rs")
            .with_summary("Entry point")
            .with_imports(vec!["std::io".to_string()]),
    );

    let config = cce_export::ExportConfig::new(root.to_path_buf(), 1).with_summary(true);
    let exporter = NlDocumentExporter::new(config);
    let (_, content_with_summary) = exporter
        .render_file(&chunks, Some(&summary))
        .expect("render with summary");
    assert!(content_with_summary.contains("- imports:"));
    assert!(content_with_summary.contains("summary:"));

    let config = cce_export::ExportConfig::new(root.to_path_buf(), 1).with_summary(false);
    let exporter = NlDocumentExporter::new(config);
    let (_, content_without_summary) = exporter
        .render_file(&chunks, Some(&summary))
        .expect("render without summary");
    assert!(!content_without_summary.contains("- imports:"));
    assert!(!content_without_summary.contains("summary:"));
}
