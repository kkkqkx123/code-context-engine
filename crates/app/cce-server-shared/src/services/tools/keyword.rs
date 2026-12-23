//! Keyword search tool.

use super::error::*;
use cce_orchestrator::{KeywordSearchRequest, KeywordSearchResponse, KeywordSearchTool};
use cce_storage_bm25::TermOperator;

use crate::context::SharedContext;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeywordOperator {
    Or,
    And,
}

impl KeywordOperator {
    /// Parse a term operator label case-insensitively. Unknown values are
    /// rejected instead of silently falling back to OR semantics.
    pub fn parse(raw: Option<&str>) -> Result<Self, ToolsServiceError> {
        match raw
            .map(|value| value.trim().to_ascii_lowercase())
            .as_deref()
        {
            None | Some("or") => Ok(Self::Or),
            Some("and") => Ok(Self::And),
            Some(other) => Err(ToolsServiceError::InvalidInput(format!(
                "unknown term_operator '{other}'; valid values: or, and"
            ))),
        }
    }

    pub(crate) fn into_term_operator(self) -> TermOperator {
        match self {
            Self::Or => TermOperator::Or,
            Self::And => TermOperator::And,
        }
    }
}

/// Keyword (BM25) search request.
#[derive(Debug, Clone)]
pub struct KeywordSpec {
    pub query: String,
    pub top_n: usize,
    pub project_id: i64,
    pub epoch: Option<i64>,
    pub offset: usize,
    pub operator: KeywordOperator,
}

/// Run keyword search against the project's full-text index.
pub async fn keyword_search(
    state: &SharedContext,
    spec: KeywordSpec,
) -> Result<KeywordSearchResponse, ToolsServiceError> {
    if spec.query.trim().is_empty() {
        return Err(ToolsServiceError::InvalidInput(
            "keyword query must not be blank".to_string(),
        ));
    }
    if spec.project_id <= 0 {
        return Err(ToolsServiceError::InvalidInput(
            "project_id must be positive".to_string(),
        ));
    }
    if spec.top_n == 0 || spec.top_n > 100 {
        return Err(ToolsServiceError::InvalidInput(
            "top_n must be between 1 and 100".to_string(),
        ));
    }
    let mut tool = KeywordSearchTool::new(state.engine.fulltext_clone());
    if let Some(store) = state.engine.metadata_store() {
        let scoped = store
            .for_project(spec.project_id)
            .map_err(|error| ToolsServiceError::Execution(error.to_string()))?;
        tool = tool.with_metadata_store(scoped);
    }
    tool.search(KeywordSearchRequest {
        query: spec.query,
        top_n: spec.top_n,
        project_id: spec.project_id,
        epoch: spec.epoch,
        offset: spec.offset,
        term_operator: spec.operator.into_term_operator(),
    })
    .await
    .map_err(|error| ToolsServiceError::Execution(error.to_string()))
}
