//! Shared helpers and pure predicates for the MCP tool implementations.

use cce_api::models::ErrorResponse;
use cce_server_shared::services::relation::{RelationServiceError, relation_error_parts};
use cce_server_shared::services::tools::ToolsServiceError;
use cce_types::error_codes;
use rmcp::model::CallToolResult;
use serde_json::Value;

/// Render a relation service failure with the same `ErrorResponse` envelope as HTTP.
pub fn relation_tool_error(
    _operation: &str,
    error: &RelationServiceError,
) -> Result<CallToolResult, rmcp::ErrorData> {
    let parts = relation_error_parts(error);
    let mut envelope = ErrorResponse::new(parts.code, parts.message);
    envelope.error.details = parts.details.map(Box::new);
    envelope.error.hint = parts.hint;
    Ok(error_envelope_result(&envelope))
}

/// Build a successful tool result carrying `structuredContent` and an identical
/// JSON text block for clients that only read `content`.
pub fn tool_success<T: serde::Serialize>(payload: T) -> CallToolResult {
    match serde_json::to_value(payload) {
        Ok(value) => CallToolResult::structured(value),
        Err(error) => tool_failure(
            error_codes::INTERNAL_ERROR,
            format!("failed to serialize tool result: {error}"),
        ),
    }
}

/// Build a structured tool error result with the shared HTTP error shape.
pub fn tool_failure(code: &'static str, message: String) -> CallToolResult {
    error_envelope_result(&ErrorResponse::new(code, message))
}

/// Build a structured tool error result with a native JSON `details` payload.
pub fn tool_failure_with_details(
    code: &'static str,
    message: String,
    details: Value,
) -> CallToolResult {
    error_envelope_result(&ErrorResponse::with_details(code, message, details))
}

/// Build a structured tool error result naming the offending field.
pub fn tool_failure_with_field(
    code: &'static str,
    message: String,
    field: &'static str,
) -> CallToolResult {
    error_envelope_result(&ErrorResponse::new(code, message).with_field(field))
}

/// Map a shared `ToolsServiceError` onto its canonical wire error code.
pub fn tool_service_failure(error: &ToolsServiceError) -> CallToolResult {
    tool_failure(error.error_code(), error.to_string())
}

fn error_envelope_result(envelope: &ErrorResponse) -> CallToolResult {
    match serde_json::to_value(envelope) {
        Ok(value) => CallToolResult::structured_error(value),
        Err(_) => CallToolResult::error(vec![rmcp::model::ContentBlock::text(format!(
            "{{\"success\":false,\"error\":{{\"code\":\"{}\",\"message\":\"failed to encode error\"}}}}",
            envelope.error.code
        ))]),
    }
}

/// Whether a tool name passes the configured allow-list. `None` allows all;
/// an empty list allows none.
pub fn is_tool_allowed(allowed: Option<&[String]>, name: &str) -> bool {
    match allowed {
        None => true,
        Some(list) => list.iter().any(|tool| tool == name),
    }
}

/// Whether a `deleted` flag vector matches the `files` vector. Empty applies
/// false to every file, a single boolean applies to all files, otherwise the
/// lengths must agree.
pub fn is_valid_deleted_shape(deleted_len: usize, files_len: usize) -> bool {
    deleted_len <= 1 || deleted_len == files_len
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn allow_list_blocks_unlisted_tools_and_empty_blocks_all() {
        assert!(is_tool_allowed(None, "search"));
        assert!(is_tool_allowed(Some(&["search".to_string()]), "search"));
        assert!(!is_tool_allowed(Some(&["search".to_string()]), "fold"));
        assert!(!is_tool_allowed(Some(&[]), "search"));
    }

    #[test]
    fn deleted_shape_accepts_all_and_per_file_forms() {
        assert!(is_valid_deleted_shape(0, 3));
        assert!(is_valid_deleted_shape(1, 3));
        assert!(is_valid_deleted_shape(3, 3));
        assert!(!is_valid_deleted_shape(2, 3));
    }

    #[test]
    fn tool_failure_emits_error_response_in_structured_and_text() {
        let result = tool_failure(error_codes::INVALID_INPUT, "bad limit".to_string());
        assert_eq!(result.is_error, Some(true));
        let structured = result
            .structured_content
            .clone()
            .expect("structured content");
        let text = match &result.content[0] {
            rmcp::model::ContentBlock::Text(text) => text.text.clone(),
            _ => panic!("tool error must carry a text block"),
        };
        let parsed: Value = serde_json::from_str(&text).expect("error is JSON");
        assert_eq!(parsed, structured);
        assert_eq!(parsed["success"], false);
        assert_eq!(parsed["error"]["code"], error_codes::INVALID_INPUT);
        assert_eq!(parsed["error"]["message"], "bad limit");
        assert!(parsed["error"].get("details").is_none());
    }

    #[test]
    fn tool_failure_with_details_keeps_native_json_array() {
        let result = tool_failure_with_details(
            error_codes::AMBIGUOUS_SYMBOL,
            "many matches".to_string(),
            json!([{"stable_id": "sym_a"}]),
        );
        let structured = result.structured_content.expect("structured content");
        assert!(structured["error"]["details"].is_array());
        assert_eq!(structured["error"]["details"][0]["stable_id"], "sym_a");
    }

    #[test]
    fn tool_success_sets_both_channels() {
        let result = tool_success(json!({"returned": 1}));
        assert_eq!(result.is_error, Some(false));
        assert_eq!(result.structured_content, Some(json!({"returned": 1})));
    }

    #[test]
    fn relation_error_parts_agree_with_known_codes() {
        let parts = relation_error_parts(&RelationServiceError::InvalidInput("x".into()));
        assert_eq!(parts.code, error_codes::INVALID_REQUEST);
        let parts = relation_error_parts(&RelationServiceError::Unavailable {
            state: cce_server_shared::runtime::RelationRuntimeState::Unloaded,
            epoch: 0,
        });
        assert_eq!(parts.code, error_codes::SERVICE_UNAVAILABLE);
    }
}
