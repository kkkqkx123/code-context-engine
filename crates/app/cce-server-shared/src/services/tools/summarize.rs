//! File summarization tool.

use super::error::*;
use cce_parser::grouper::PreprocessingPipeline;
use cce_parser::parser::ParseCoordinator;
use cce_parser::summary::RuleBasedGenerator;
use cce_scanner::{FSScanner, ScanOptions};
use cce_utils::file::read_file_to_utf8_async;
use std::path::PathBuf;
use tracing::{debug, info};

#[derive(Debug, Clone)]
pub struct SummarySpec {
    pub file_paths: Vec<String>,
    pub directory_paths: Vec<String>,
    pub extensions: Vec<String>,
    pub exclude_dirs: Vec<String>,
    pub respect_gitignore: bool,
    pub ignore_patterns: Vec<String>,
    pub max_files: usize,
}

/// One generated file summary.
#[derive(Debug, Clone)]
pub struct SummaryItem {
    pub file_path: String,
    pub language: String,
    pub summary: String,
    pub main_entities: Vec<String>,
    pub imports: Vec<String>,
    pub exports: Vec<String>,
    pub entity_count: u32,
    pub line_count: u32,
    pub tags: Vec<String>,
    pub importance_level: String,
    pub success: bool,
    pub error: Option<String>,
}

/// Result of a summary generation request.
#[derive(Debug, Clone)]
pub struct SummaryOutcome {
    pub items: Vec<SummaryItem>,
    pub warnings: Vec<String>,
    pub success_count: usize,
    pub failed_count: usize,
    pub elapsed_ms: u64,
}

impl SummaryOutcome {
    /// Whether the request produced any usable summary.
    pub fn succeeded(&self) -> bool {
        self.failed_count == 0 || self.success_count > 0
    }
}

pub(crate) fn summary_failure(file_path: String, message: String) -> SummaryItem {
    SummaryItem {
        file_path,
        language: String::new(),
        summary: String::new(),
        main_entities: Vec::new(),
        imports: Vec::new(),
        exports: Vec::new(),
        entity_count: 0,
        line_count: 0,
        tags: Vec::new(),
        importance_level: "unknown".to_string(),
        success: false,
        error: Some(message),
    }
}

/// Collect the files a summary request addresses, honouring scan options.
pub(crate) fn collect_files(spec: &SummarySpec) -> (Vec<PathBuf>, Vec<String>) {
    let mut files = Vec::new();
    let mut warnings = Vec::new();
    for path in &spec.file_paths {
        let path_buf = PathBuf::from(path);
        if path_buf.is_file() {
            files.push(path_buf);
        } else {
            warnings.push(format!("File does not exist or is not a file: {path}"));
        }
    }
    let include_patterns: Vec<String> = spec
        .extensions
        .iter()
        .map(|extension| format!("**/*.{extension}"))
        .collect();
    for dir_path in &spec.directory_paths {
        let dir_path_buf = PathBuf::from(dir_path);
        if !dir_path_buf.exists() {
            warnings.push(format!("Directory does not exist: {dir_path}"));
            continue;
        }
        if !dir_path_buf.is_dir() {
            warnings.push(format!("Path is not a directory: {dir_path}"));
            continue;
        }
        let options = ScanOptions {
            root_path: dir_path.clone(),
            include_patterns: include_patterns.clone(),
            exclude_patterns: spec.exclude_dirs.clone(),
            respect_gitignore: spec.respect_gitignore,
            gitignore_patterns: spec.ignore_patterns.clone(),
            follow_symlinks: false,
            gitignore_path: None,
            max_content_size: None,
            max_file_size: None,
            parallelism: None,

            retained_bytes_budget: 0,
        };
        let mut scanner = FSScanner::new();
        match scanner.scan(&options) {
            Ok(entries) => {
                debug!(count = entries.len(), dir = %dir_path, "Scanned directory");
                files.extend(entries.into_iter().map(|entry| entry.path));
            }
            Err(error) => warnings.push(format!("Scanning directory failed {dir_path}: {error}")),
        }
    }
    if files.len() > spec.max_files {
        warnings.push(format!(
            "The number of files exceeds the limit {}, only the first {} files will be processed",
            spec.max_files,
            files.len()
        ));
        files.truncate(spec.max_files);
    }
    let mut seen = std::collections::HashSet::new();
    files.retain(|path| seen.insert(path.to_string_lossy().to_string()));
    (files, warnings)
}

/// Generate temporary summaries without storing anything.
pub async fn summarize(spec: SummarySpec) -> Result<SummaryOutcome, ToolsServiceError> {
    if spec.file_paths.is_empty() && spec.directory_paths.is_empty() {
        return Err(ToolsServiceError::InvalidInput(
            "Must provide file_paths or directory_paths".to_string(),
        ));
    }
    let start = std::time::Instant::now();
    let (files, warnings) = collect_files(&spec);
    info!(count = files.len(), "Processing files for summary");

    let generator = RuleBasedGenerator::new();
    let pipeline = PreprocessingPipeline::new();
    let mut parser = ParseCoordinator::new();
    let mut items = Vec::new();
    let mut success_count = 0;
    let mut failed_count = 0;
    for file_path in files {
        let path = file_path.to_string_lossy().to_string();
        debug!(path = %path, "Processing file");
        let content = match read_file_to_utf8_async(&file_path).await {
            Ok(content) => content,
            Err(error) => {
                items.push(summary_failure(path, format!("fail to read file: {error}")));
                failed_count += 1;
                continue;
            }
        };
        let parsed = match parser.parse(&path, &content) {
            Ok(parsed) => parsed,
            Err(error) => {
                items.push(summary_failure(
                    path,
                    format!("fail to parse file: {error}"),
                ));
                failed_count += 1;
                continue;
            }
        };
        // Grouping enriches the summary with structure the parser alone does
        // not expose (group headers, ordering, cross-entity context).
        let groups = pipeline.process(&parsed);
        let summary = generator.generate_with_groups(&parsed, &groups).await;
        items.push(SummaryItem {
            file_path: path,
            language: summary.language,
            summary: summary.summary_text,
            main_entities: summary.main_entities,
            imports: summary.imports,
            exports: summary.exports,
            entity_count: summary.entity_count,
            line_count: summary.line_count,
            tags: summary.tags,
            importance_level: format!("{:?}", summary.importance_level).to_lowercase(),
            success: true,
            error: None,
        });
        success_count += 1;
    }
    let elapsed_ms = start.elapsed().as_millis() as u64;
    info!(
        total = items.len(),
        success = success_count,
        failed = failed_count,
        elapsed_ms,
        "Summary generation completed"
    );
    Ok(SummaryOutcome {
        items,
        warnings,
        success_count,
        failed_count,
        elapsed_ms,
    })
}
