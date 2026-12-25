//! Reference and navigation tools.

use super::error::*;
use cce_orchestrator::{
    FindReferencesRequest, FindReferencesResponse, FindReferencesTool, GetSymbolsRequest,
    GetSymbolsResponse, GetSymbolsTool, GotoDefinitionRequest, GotoDefinitionResponse,
    GotoDefinitionTool,
};

use crate::context::SharedContext;

pub async fn find_references(
    state: &SharedContext,
    project_id: i64,
    request: FindReferencesRequest,
) -> ToolAnswer<FindReferencesResponse> {
    let (snapshot, capability) = match relation_tool_context(state, project_id).await {
        Ok(context) => context,
        Err((relation_info, failure)) => {
            return ToolAnswer {
                result: Err(failure),
                relation_info,
            };
        }
    };
    let mut tool = FindReferencesTool::new(snapshot.index.clone(), project_id);
    if let Some(store) = state.engine.metadata_store()
        && let Ok(project) = store.for_project(project_id)
    {
        tool = tool.with_metadata_store(project);
    }
    ToolAnswer {
        result: tool
            .find_references(request)
            .await
            .map_err(|error| ToolFailure::execution(error.to_string())),
        relation_info: Some(capability),
    }
}

/// List symbols of one or more files.
pub async fn get_symbols(
    state: &SharedContext,
    project_id: i64,
    request: GetSymbolsRequest,
) -> ToolAnswer<GetSymbolsResponse> {
    let (snapshot, capability) = match relation_tool_context(state, project_id).await {
        Ok(context) => context,
        Err((relation_info, failure)) => {
            return ToolAnswer {
                result: Err(failure),
                relation_info,
            };
        }
    };
    let tool = GetSymbolsTool::new(snapshot.index.clone());
    ToolAnswer {
        result: tool
            .get_symbols(request)
            .map_err(|error| ToolFailure::execution(error.to_string())),
        relation_info: Some(capability),
    }
}

/// Jump to the definition of a symbol.
pub async fn goto_definition(
    state: &SharedContext,
    project_id: i64,
    request: GotoDefinitionRequest,
) -> ToolAnswer<GotoDefinitionResponse> {
    let (snapshot, capability) = match relation_tool_context(state, project_id).await {
        Ok(context) => context,
        Err((relation_info, failure)) => {
            return ToolAnswer {
                result: Err(failure),
                relation_info,
            };
        }
    };
    let mut tool = GotoDefinitionTool::new(snapshot.index.clone(), project_id);
    if let Some(store) = state.engine.metadata_store()
        && let Ok(project) = store.for_project(project_id)
    {
        tool = tool.with_metadata_store(project);
    }
    ToolAnswer {
        result: tool
            .goto_definition(request)
            .await
            .map_err(|error| ToolFailure::execution(error.to_string())),
        relation_info: Some(capability),
    }
}

/// Wire label of an orchestrator symbol kind.
pub fn symbol_kind_wire_name(kind: cce_orchestrator::SymbolKind) -> String {
    use cce_orchestrator::SymbolKind as K;
    match kind {
        K::File => "file",
        K::Module => "module",
        K::Namespace => "namespace",
        K::Package => "package",
        K::Class => "class",
        K::Method => "method",
        K::Property => "property",
        K::Field => "field",
        K::Constructor => "constructor",
        K::Enum => "enum",
        K::Interface => "interface",
        K::Function => "function",
        K::Variable => "variable",
        K::Constant => "constant",
        K::String => "string",
        K::Number => "number",
        K::Boolean => "boolean",
        K::Array => "array",
        K::Object => "object",
        K::Key => "key",
        K::Null => "null",
        K::EnumMember => "enum_member",
        K::Struct => "struct",
        K::Event => "event",
        K::Operator => "operator",
    }
    .to_string()
}

/// Convert an orchestrator symbol onto its wire shape.
pub fn symbol_info_to_wire(value: cce_orchestrator::SymbolInfo) -> cce_api::models::SymbolInfo {
    let cce_orchestrator::SymbolInfo {
        name,
        kind,
        line,
        end_line,
        detail,
        children,
    } = value;
    cce_api::models::SymbolInfo {
        name,
        kind: symbol_kind_wire_name(kind),
        line,
        end_line,
        detail,
        children: children.map(|items| items.into_iter().map(symbol_info_to_wire).collect()),
    }
}

/// Symbol outline of one project file: total line count plus the snapshot
/// symbols of the file in wire shape.
pub async fn file_outline(
    state: &SharedContext,
    project_id: i64,
    path: &str,
) -> Result<(usize, Vec<cce_api::models::SymbolInfo>), ToolsServiceError> {
    let window = super::file_io::read_file(state, project_id, path, Some(1), Some(1)).await?;
    let answer = get_symbols(
        state,
        project_id,
        GetSymbolsRequest {
            paths: vec![path.to_string()],
        },
    )
    .await;
    let result = answer
        .result
        .map_err(|failure| ToolsServiceError::Execution(failure.message))?;
    let entry = result
        .results
        .into_iter()
        .next()
        .ok_or_else(|| ToolsServiceError::Execution("no symbol result for file".to_string()))?;
    if !entry.success {
        return Err(ToolsServiceError::Execution(
            entry
                .error
                .unwrap_or_else(|| "file outline unavailable".to_string()),
        ));
    }
    let symbols = entry
        .symbols
        .unwrap_or_default()
        .into_iter()
        .map(symbol_info_to_wire)
        .collect();
    Ok((window.total_lines, symbols))
}
