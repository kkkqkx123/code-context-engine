//! File fold tool.

use super::error::*;
use cce_orchestrator::{
    FileFoldBatchItem, FileFoldBatchRequest, FileFoldBatchResponse, FileFoldMode, FileFoldRequest,
    FileFoldResponse, FileFoldTool,
};
use cce_parser::parser::ParseCoordinator;
use cce_types::language::Language;

#[derive(Debug, Clone)]
pub struct FoldSpec {
    pub text: String,
    pub language: Option<String>,
    pub file_name: Option<String>,
    pub max_tokens: Option<usize>,
    pub mode: Option<String>,
}

/// One batch fold entry.
#[derive(Debug, Clone)]
pub struct FoldBatchItemSpec {
    pub id: String,
    pub text: String,
    pub language: Option<String>,
    pub file_name: Option<String>,
    pub max_tokens: Option<usize>,
    pub mode: Option<String>,
}

/// Batch fold request with global defaults.
#[derive(Debug, Clone)]
pub struct FoldBatchSpec {
    pub items: Vec<FoldBatchItemSpec>,
    pub language: Option<String>,
    pub max_tokens: Option<usize>,
    pub mode: Option<String>,
    pub max_concurrency: Option<usize>,
}

pub(crate) fn resolve_language(name: Option<&str>) -> Option<Language> {
    name.and_then(Language::from_name)
}

/// Parse a caller-supplied fold mode strictly. Unknown values are errors
/// rather than silently folding in detailed mode.
pub(crate) fn parse_fold_mode(
    mode: Option<&str>,
) -> Result<Option<FileFoldMode>, ToolsServiceError> {
    let Some(raw) = mode else {
        return Ok(None);
    };
    match raw.trim().to_ascii_lowercase().as_str() {
        "detailed" => Ok(Some(FileFoldMode::Detailed)),
        "minimal" => Ok(Some(FileFoldMode::Minimal)),
        _ => Err(ToolsServiceError::InvalidInput(format!(
            "unknown fold mode '{raw}'; valid modes: detailed, minimal"
        ))),
    }
}

pub(crate) fn fold_request(spec: FoldSpec) -> Result<FileFoldRequest, ToolsServiceError> {
    let mode = parse_fold_mode(spec.mode.as_deref())?;
    let mut request = FileFoldRequest::new(spec.text);
    if let Some(language) = resolve_language(spec.language.as_deref()) {
        request = request.with_language(language);
    }
    if let Some(file_name) = spec.file_name {
        request = request.with_file_name(file_name);
    }
    if let Some(max_tokens) = spec.max_tokens {
        request = request.with_max_tokens(max_tokens);
    }
    if let Some(mode) = mode {
        request = request.with_mode(mode);
    }
    Ok(request)
}

/// Fold one text fragment. Degenerate inputs degrade instead of erroring;
/// invalid mode labels are rejected as invalid input.
pub fn fold(spec: FoldSpec) -> Result<FileFoldResponse, ToolsServiceError> {
    let mut coordinator = ParseCoordinator::new();
    Ok(FileFoldTool::fold(&mut coordinator, fold_request(spec)?))
}

/// Fold several text fragments with shared defaults.
pub fn fold_batch(spec: FoldBatchSpec) -> Result<FileFoldBatchResponse, ToolsServiceError> {
    if let Some(concurrency) = spec.max_concurrency
        && !(1..=16).contains(&concurrency)
    {
        return Err(ToolsServiceError::InvalidInput(
            "max_concurrency must be between 1 and 16".to_string(),
        ));
    }
    // Validate top-level and per-item modes before building entries so invalid
    // modes fail the request instead of falling back to detailed folding.
    parse_fold_mode(spec.mode.as_deref())?;
    for item in &spec.items {
        parse_fold_mode(item.mode.as_deref())?;
    }
    let mut entries = Vec::with_capacity(spec.items.len());
    for item in spec.items {
        let mut entry = FileFoldBatchItem::new(item.id, item.text);
        let language = resolve_language(item.language.as_deref())
            .or_else(|| resolve_language(spec.language.as_deref()));
        if let Some(language) = language {
            entry = entry.with_language(language);
        }
        if let Some(file_name) = item.file_name {
            entry = entry.with_file_name(file_name);
        }
        if let Some(max_tokens) = item.max_tokens.or(spec.max_tokens) {
            entry = entry.with_max_tokens(max_tokens);
        }
        if let Some(mode) = parse_fold_mode(item.mode.as_deref().or(spec.mode.as_deref()))? {
            entry = entry.with_mode(mode);
        }
        entries.push(entry);
    }
    let items = entries;
    let mut request = FileFoldBatchRequest::new(items);
    if let Some(max_concurrency) = spec.max_concurrency {
        request = request.with_max_concurrency(max_concurrency);
    }
    FileFoldTool::fold_batch(request)
        .map_err(|error| ToolsServiceError::InvalidInput(error.to_string()))
}
