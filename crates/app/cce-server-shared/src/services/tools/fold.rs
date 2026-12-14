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

pub(crate) fn fold_request(spec: FoldSpec) -> FileFoldRequest {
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
    if let Some(mode) = spec.mode.as_deref() {
        request = request.with_mode(FileFoldMode::parse(Some(mode)));
    }
    request
}

/// Fold one text fragment. Degenerate inputs degrade instead of erroring.
pub fn fold(spec: FoldSpec) -> FileFoldResponse {
    let mut coordinator = ParseCoordinator::new();
    FileFoldTool::fold(&mut coordinator, fold_request(spec))
}

/// Fold several text fragments with shared defaults.
pub fn fold_batch(spec: FoldBatchSpec) -> Result<FileFoldBatchResponse, ToolsServiceError> {
    let items = spec
        .items
        .into_iter()
        .map(|item| {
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
            if let Some(mode) = item.mode.as_deref().or(spec.mode.as_deref()) {
                entry = entry.with_mode(FileFoldMode::parse(Some(mode)));
            }
            entry
        })
        .collect();
    let mut request = FileFoldBatchRequest::new(items);
    if let Some(max_concurrency) = spec.max_concurrency {
        request = request.with_max_concurrency(max_concurrency);
    }
    FileFoldTool::fold_batch(request)
        .map_err(|error| ToolsServiceError::InvalidInput(error.to_string()))
}
