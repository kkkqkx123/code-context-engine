//! Indexing, incremental indexing, single-file parsing and summary generation.

use cce_api::models::{
    IncrementalIndexRequest, IncrementalIndexResponse, ParseRequest, ParseResponse, SummaryRequest,
    SummaryResponse,
};
use cce_api::paths;

use crate::error::ClientError;
use crate::transport::{Client, INTERACTIVE_BUDGET};

impl Client {
    /// Add and remove individual files from an existing index.
    pub async fn incremental_index(
        &self,
        project_id: i64,
        request: &IncrementalIndexRequest,
    ) -> Result<IncrementalIndexResponse, ClientError> {
        self.post_json(
            paths::project_scoped(paths::PROJECT_INDEX_INCREMENTAL_TEMPLATE, project_id),
            request,
            self.long_task_budget(),
        )
        .await
    }

    /// Parse one file and report its entities and relations without storing.
    pub async fn parse_file(&self, request: &ParseRequest) -> Result<ParseResponse, ClientError> {
        self.post_json(paths::PARSE.to_string(), request, INTERACTIVE_BUDGET)
            .await
    }

    /// Generate natural-language summaries for files or directories.
    pub async fn summary(&self, request: &SummaryRequest) -> Result<SummaryResponse, ClientError> {
        self.post_json(paths::SUMMARY.to_string(), request, self.long_task_budget())
            .await
    }
}
