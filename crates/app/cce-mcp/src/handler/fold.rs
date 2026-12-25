//! Stateless file folding tools for the MCP surface.
//!
//! Fold tools carry no project context: raw text goes straight to the parser
//! coordinator, degrading to truncated text with `structure_known=false` for
//! unknown languages or parse failures.

use rmcp::model::CallToolResult;
use serde::Deserialize;

use super::support::{tool_service_failure, tool_success};

/// Arguments for stateless file folding (no project context).
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FoldArgs {
    /// Raw source text to fold.
    pub text: String,
    /// Optional language hint (e.g. "rust", "python").
    #[serde(default)]
    pub language: Option<String>,
    /// Optional file name hint for suffix inference.
    #[serde(default)]
    pub file_name: Option<String>,
    /// Optional token budget for the folded text.
    #[serde(default)]
    pub max_tokens: Option<usize>,
    /// Optional fold mode ("detailed" or "minimal").
    #[serde(default)]
    #[schemars(extend("enum" = ["detailed", "minimal"]))]
    pub mode: Option<String>,
}

/// One batch fold entry mirroring the HTTP batch fold item shape.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct FoldBatchItemArgs {
    /// Caller-provided stable identifier echoed in the paired result.
    pub id: String,
    /// Raw source text to fold.
    pub text: String,
    /// Optional language hint.
    #[serde(default)]
    pub language: Option<String>,
    /// Optional file name hint.
    #[serde(default)]
    pub file_name: Option<String>,
    /// Optional token budget for the folded text.
    #[serde(default)]
    pub max_tokens: Option<usize>,
    /// Optional fold mode (detailed or minimal).
    #[serde(default)]
    #[schemars(extend("enum" = ["detailed", "minimal"]))]
    pub mode: Option<String>,
}

/// Arguments for stateless batch file folding (no project context).
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct FoldBatchArgs {
    /// Entries to fold.
    #[schemars(length(min = 1))]
    pub items: Vec<FoldBatchItemArgs>,
    /// Global language default for items without an explicit hint.
    #[serde(default)]
    pub language: Option<String>,
    /// Global token budget default.
    #[serde(default)]
    pub max_tokens: Option<usize>,
    /// Global fold mode default.
    #[serde(default)]
    #[schemars(extend("enum" = ["detailed", "minimal"]))]
    pub mode: Option<String>,
}

/// Parse an optional wire fold mode; invalid labels are tool failures.
fn mode_of(raw: Option<String>) -> Result<Option<cce_api::models::FoldMode>, CallToolResult> {
    match raw {
        None => Ok(None),
        Some(label) => cce_api::models::FoldMode::parse(&label)
            .map(Some)
            .ok_or_else(|| {
                super::support::tool_failure(
                    cce_types::error_codes::INVALID_INPUT,
                    format!("mode must be 'detailed' or 'minimal', got '{label}'"),
                )
            }),
    }
}

/// Run the single fold tool call.
pub async fn fold(args: FoldArgs) -> Result<CallToolResult, rmcp::ErrorData> {
    use cce_server_shared::services::tools::{self, FoldSpec};

    let mode = match mode_of(args.mode) {
        Ok(mode) => mode,
        Err(failure) => return Ok(failure),
    };
    let folded = match tools::fold(FoldSpec {
        text: args.text,
        language: args.language,
        file_name: args.file_name,
        max_tokens: args.max_tokens,
        mode,
    }) {
        Ok(folded) => folded,
        Err(error) => return Ok(tool_service_failure(&error)),
    };
    Ok(tool_success(cce_api::models::FoldResponse {
        folded_text: folded.folded_text,
        language: folded.language,
        structure_known: folded.structure_known,
        original_tokens: folded.original_tokens,
        folded_tokens: folded.folded_tokens,
        kept_sections: folded.kept_sections,
        dropped_sections: folded.dropped_sections,
    }))
}

/// Run the batch fold tool call.
pub async fn fold_batch(args: FoldBatchArgs) -> Result<CallToolResult, rmcp::ErrorData> {
    use cce_server_shared::services::tools::{self, FoldBatchItemSpec, FoldBatchSpec};

    let mode = match mode_of(args.mode.clone()) {
        Ok(mode) => mode,
        Err(failure) => return Ok(failure),
    };
    let mut items = Vec::with_capacity(args.items.len());
    for item in &args.items {
        let item_mode = match mode_of(item.mode.clone()) {
            Ok(mode) => mode,
            Err(failure) => return Ok(failure),
        };
        items.push(FoldBatchItemSpec {
            id: item.id.clone(),
            text: item.text.clone(),
            language: item.language.clone(),
            file_name: item.file_name.clone(),
            max_tokens: item.max_tokens,
            mode: item_mode,
        });
    }
    let spec = FoldBatchSpec {
        items,
        language: args.language.clone(),
        max_tokens: args.max_tokens,
        mode,
        max_concurrency: None,
    };
    match tools::fold_batch(spec) {
        Ok(folded) => Ok(tool_success(cce_api::models::BatchFoldResponse {
            results: folded
                .results
                .into_iter()
                .map(|entry| cce_api::models::BatchFoldResultItem {
                    id: entry.id,
                    folded_text: entry.folded_text,
                    language: entry.language,
                    structure_known: entry.structure_known,
                    original_tokens: entry.original_tokens,
                    folded_tokens: entry.folded_tokens,
                    kept_sections: entry.kept_sections,
                    dropped_sections: entry.dropped_sections,
                })
                .collect(),
            stats: cce_api::models::BatchFoldStats {
                total_original_tokens: folded.stats.total_original_tokens,
                total_folded_tokens: folded.stats.total_folded_tokens,
                structure_known_count: folded.stats.structure_known_count,
            },
        })),
        Err(error) => Ok(tool_service_failure(&error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fold_args_default_to_none() {
        let args: FoldArgs = serde_json::from_value(serde_json::json!({"text": "fn main() {}"}))
            .expect("minimal fold args deserialize");
        assert!(args.language.is_none());
        assert!(args.file_name.is_none());
        assert!(args.max_tokens.is_none());
        assert!(args.mode.is_none());
        let batch: FoldBatchArgs = serde_json::from_value(
            serde_json::json!({"items": [{"id": "a", "text": "fn a() {}"}]}),
        )
        .expect("minimal fold batch args deserialize");
        assert_eq!(batch.items.len(), 1);
        assert!(batch.language.is_none());
    }
}
