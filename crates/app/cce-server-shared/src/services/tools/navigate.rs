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
