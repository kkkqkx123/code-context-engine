//! File parsing views.

use super::error::*;
use cce_parser::parser::ParseCoordinator;

#[derive(Debug, Clone)]
pub struct ParsedEntityView {
    pub id: u64,
    pub kind: String,
    pub name: String,
    pub signature: String,
    pub start_line: u32,
    pub end_line: u32,
    pub doc_comment: Option<String>,
}

/// One raw relation of a parsed file, with intra-file endpoints resolved.
#[derive(Debug, Clone)]
pub struct ParsedRelationView {
    pub caller_id: u64,
    pub callee_id: u64,
    pub relation_type: String,
    pub line: u32,
}

/// Result of parsing one file on demand.
#[derive(Debug, Clone)]
pub struct ParsedFileView {
    pub file_path: String,
    pub language: String,
    pub encoding: String,
    pub entities: Vec<ParsedEntityView>,
    pub relations: Vec<ParsedRelationView>,
    pub elapsed_ms: u64,
}

/// Parse one file from disk into entities and intra-file relations.
pub async fn parse_file(file_path: &str) -> Result<ParsedFileView, ToolsServiceError> {
    let start = std::time::Instant::now();
    if file_path.trim().is_empty() {
        return Err(ToolsServiceError::InvalidInput(
            "File path cannot be empty".to_string(),
        ));
    }
    let (content, encoding) =
        cce_utils::file::read_file_to_utf8_with_encoding_async(std::path::Path::new(file_path))
            .await
            .map_err(|error| {
                ToolsServiceError::InvalidInput(format!("Unable to read file: {error}"))
            })?;
    let mut parser = ParseCoordinator::new();
    let parsed = parser
        .parse(file_path, &content)
        .map_err(|error| ToolsServiceError::Execution(error.to_string()))?;
    let entities = parsed
        .entities
        .iter()
        .map(|entity| ParsedEntityView {
            id: entity.id.0,
            kind: format!("{:?}", entity.kind),
            name: entity.name.clone(),
            signature: entity.signature.clone(),
            start_line: entity.span.start_position.row as u32 + 1,
            end_line: entity.span.end_position.row as u32 + 1,
            doc_comment: entity.doc_comment.clone(),
        })
        .collect();
    let entity_by_name: std::collections::HashMap<&str, u64> = parsed
        .entities
        .iter()
        .map(|entity| (entity.name.as_str(), entity.id.0))
        .collect();
    let relations = parsed
        .raw_relations
        .iter()
        .map(|relation| ParsedRelationView {
            caller_id: relation.src.0,
            callee_id: entity_by_name
                .get(relation.dst_name.as_str())
                .copied()
                .unwrap_or(0),
            relation_type: relation.relation_type.to_string(),
            line: relation.span.start_position.row as u32 + 1,
        })
        .collect();
    Ok(ParsedFileView {
        file_path: file_path.to_string(),
        language: parsed.language.to_string(),
        encoding,
        entities,
        relations,
        elapsed_ms: start.elapsed().as_millis() as u64,
    })
}
