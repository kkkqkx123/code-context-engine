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
    /// Parse a term operator label, case-insensitively; `Or` is the default.
    pub fn parse(raw: Option<&str>) -> Self {
        match raw.map(str::to_ascii_lowercase).as_deref() {
            Some("and") => Self::And,
            _ => Self::Or,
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
    let mut tool = KeywordSearchTool::new(state.engine.fulltext_clone());
    if let Some(store) = state.engine.metadata_store()
        && let Ok(store) = store.for_project(spec.project_id)
    {
        tool = tool.with_metadata_store(store);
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
