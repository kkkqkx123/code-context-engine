//! File and entity lookup tools for the MCP surface.
//!
//! `read_file` returns bounded, line-numbered source windows of project
//! files; `file_outline` lists the symbol skeleton of one file; and
//! `entity_detail` resolves one stable symbol id to its definition. All
//! three are read-only and budget-bounded.

use std::sync::Arc;

use cce_api::models::{FunctionDetailResponse, FunctionInfo};
use cce_server_shared::context::SharedContext;
use cce_server_shared::services::{relation, tools};
use cce_types::error_codes;
use rmcp::model::CallToolResult;
use serde::Deserialize;
use serde_json::json;

use super::support::{relation_tool_error, tool_failure, tool_service_failure, tool_success};

/// Arguments for a bounded project file read.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadFileArgs {
    /// Project ID the file belongs to (required).
    #[schemars(range(min = 1))]
    pub project_id: i64,
    /// Project-relative file path.
    #[schemars(length(min = 1))]
    pub path: String,
    /// 1-based first line to return (default 1).
    #[serde(default)]
    #[schemars(range(min = 1))]
    pub start_line: Option<usize>,
    /// Maximum lines to return (default 200, range 1..=2000).
    #[serde(default)]
    #[schemars(range(min = 1, max = 2000))]
    pub limit: Option<usize>,
}

/// Arguments for a single-file symbol outline.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct FileOutlineArgs {
    /// Project ID the file belongs to (required).
    #[schemars(range(min = 1))]
    pub project_id: i64,
    /// Project-relative file path.
    #[schemars(length(min = 1))]
    pub path: String,
}

/// Arguments for entity detail lookup by stable symbol id.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct EntityDetailArgs {
    /// Project ID the entity belongs to (required).
    #[schemars(range(min = 1))]
    pub project_id: i64,
    /// Stable symbol ID (for example `sym_…`).
    #[schemars(length(min = 1))]
    pub entity_id: String,
}

/// Run the bounded project file read.
pub async fn read_file(
    state: &Arc<SharedContext>,
    args: ReadFileArgs,
) -> Result<CallToolResult, rmcp::ErrorData> {
    if args.project_id <= 0 {
        return Ok(tool_failure_with_field_msg(
            error_codes::INVALID_INPUT,
            "project_id must be positive",
            "project_id",
        ));
    }
    match tools::read_file(
        state,
        args.project_id,
        &args.path,
        args.start_line,
        args.limit,
    )
    .await
    {
        Ok(view) => Ok(tool_success(json!({
            "path": view.path,
            "start_line": view.start_line,
            "end_line": view.end_line,
            "total_lines": view.total_lines,
            "lines": view.lines,
            "truncated": view.truncated,
        }))),
        Err(error) => Ok(tool_service_failure(&error)),
    }
}

fn tool_failure_with_field_msg(
    code: &'static str,
    message: &str,
    field: &'static str,
) -> CallToolResult {
    super::support::tool_failure_with_field(code, message.to_string(), field)
}

/// Run the single-file symbol outline via the shared symbol tool.
pub async fn file_outline(
    state: &Arc<SharedContext>,
    args: FileOutlineArgs,
) -> Result<CallToolResult, rmcp::ErrorData> {
    use cce_orchestrator::GetSymbolsRequest;

    let answer = tools::get_symbols(
        state,
        args.project_id,
        GetSymbolsRequest {
            paths: vec![args.path.clone()],
        },
    )
    .await;
    match answer.result {
        Ok(result) => Ok(tool_success(json!({
            "path": args.path,
            "result": result,
            "relation_info": answer.relation_info,
        }))),
        Err(failure) => Ok(tool_failure(failure.code, failure.message)),
    }
}

/// Run the entity detail lookup by stable symbol id.
pub async fn entity_detail(
    state: &Arc<SharedContext>,
    args: EntityDetailArgs,
) -> Result<CallToolResult, rmcp::ErrorData> {
    match relation::function_detail(state, args.project_id, &args.entity_id).await {
        Ok(detail) => {
            let relation_epoch = detail.stamp.relation_epoch;
            let relation_info = detail.stamp.stale;
            Ok(tool_success(FunctionDetailResponse {
                success: true,
                relation_epoch,
                function: FunctionInfo {
                    id: detail.entity.stable_id,
                    name: detail.entity.name,
                    signature: detail.signature,
                    file_path: detail.entity.file_path,
                    start_line: detail.start_line,
                    end_line: detail.end_line,
                    doc_comment: detail.doc_comment,
                },
                relation_info,
            }))
        }
        Err(error) => relation_tool_error("entity_detail", &error),
    }
}

#[cfg(test)]
mod tests {
    use super::ReadFileArgs;

    #[test]
    fn read_file_args_use_start_line_and_reject_legacy_offset() {
        let ok: ReadFileArgs = serde_json::from_value(serde_json::json!({
            "project_id": 1,
            "path": "src/lib.rs",
            "start_line": 10,
            "limit": 50
        }))
        .expect("start_line is accepted");
        assert_eq!(ok.start_line, Some(10));
        assert_eq!(ok.limit, Some(50));

        let legacy = serde_json::from_value::<ReadFileArgs>(serde_json::json!({
            "project_id": 1,
            "path": "src/lib.rs",
            "offset": 10
        }));
        assert!(legacy.is_err(), "legacy offset field must be rejected");
    }
}
