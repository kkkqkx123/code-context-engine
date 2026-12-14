//! AST diagnosis tool.

use super::error::*;
use super::fold::*;
use cce_orchestrator::{AstDiagnosis, DiagnosisRequest, DiagnosisResponse};

#[derive(Debug, Clone)]
pub struct DiagnosisSpec {
    pub code: String,
    pub language: Option<String>,
    pub file_name: Option<String>,
    pub include_ast: bool,
}

/// A byte offset or line/column pair, described without parser types.
#[derive(Debug, Clone, Copy)]
pub struct PositionView {
    pub row: usize,
    pub column: usize,
}

/// A source span described without parser types.
#[derive(Debug, Clone, Copy)]
pub struct SpanView {
    pub start_byte: usize,
    pub end_byte: usize,
    pub start: PositionView,
    pub end: PositionView,
}

/// One AST node of a diagnosis result.
#[derive(Debug, Clone)]
pub struct AstNodeView {
    pub kind: String,
    pub text: String,
    pub span: SpanView,
    pub children: Vec<AstNodeView>,
}

/// One diagnostic reported for a source fragment.
#[derive(Debug, Clone)]
pub struct DiagnosticView {
    pub kind: String,
    pub position: PositionView,
    pub span: Option<SpanView>,
    pub message: String,
    pub precision: String,
}

/// Diagnosis result described without parser types.
#[derive(Debug, Clone)]
pub struct DiagnosisView {
    pub language: String,
    pub is_valid: bool,
    pub ast: Option<AstNodeView>,
    pub diagnostics: Vec<DiagnosticView>,
}

pub(crate) fn position_view(position: cce_types::position::Position) -> PositionView {
    PositionView {
        row: position.row,
        column: position.column,
    }
}

pub(crate) fn span_view(span: cce_types::position::Span) -> SpanView {
    SpanView {
        start_byte: span.start_byte,
        end_byte: span.end_byte,
        start: position_view(span.start_position),
        end: position_view(span.end_position),
    }
}

pub(crate) fn ast_node_view(node: cce_parser::parser::ast_parser::AstNode) -> AstNodeView {
    AstNodeView {
        kind: node.kind,
        text: node.text,
        span: span_view(node.span),
        children: node.children.into_iter().map(ast_node_view).collect(),
    }
}

pub(crate) fn diagnosis_view(response: DiagnosisResponse) -> DiagnosisView {
    let DiagnosisResponse {
        language,
        is_valid,
        ast,
        diagnostics,
    } = response;
    DiagnosisView {
        language,
        is_valid,
        ast: ast.map(ast_node_view),
        diagnostics: diagnostics
            .into_iter()
            .map(|entry| DiagnosticView {
                kind: format!("{:?}", entry.kind),
                position: position_view(entry.position),
                span: entry.span.map(span_view),
                message: entry.message,
                precision: format!("{:?}", entry.precision),
            })
            .collect(),
    }
}

/// Diagnose one source fragment for syntax errors.
pub fn diagnose(spec: DiagnosisSpec) -> Result<DiagnosisView, ToolsServiceError> {
    let mut request = DiagnosisRequest::new(&spec.code);
    if let Some(language) = resolve_language(spec.language.as_deref()) {
        request = request.with_language(language);
    }
    if let Some(file_name) = spec.file_name.as_deref() {
        request = request.with_file_name(file_name);
    }
    request = request.with_ast(spec.include_ast);
    AstDiagnosis::new()
        .diagnose(request)
        .map(diagnosis_view)
        .map_err(|error| ToolsServiceError::Execution(error.to_string()))
}
