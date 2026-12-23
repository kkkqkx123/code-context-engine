//! Tool dispatch.

use super::commands::*;
use super::handlers::*;
use super::*;

use anyhow::Result;

use cce_client::Client;

pub async fn execute_with_client(
    cmd: &ToolCommands,
    client: &Client,
    verbose: bool,
    project_id: Option<i64>,
) -> Result<()> {
    match cmd {
        ToolCommands::Compress {
            file_path,
            include_entities,
            include_groups,
        } => {
            execute_compress_with_client(
                file_path,
                *include_entities,
                *include_groups,
                project_id,
                client,
                verbose,
            )
            .await
        }
        ToolCommands::BatchCompress {
            file_paths,
            include_entities,
            include_groups,
            max_concurrency,
        } => {
            crate::commands::batch_compress::execute_with_client(
                file_paths,
                *include_entities,
                *include_groups,
                max_concurrency.unwrap_or(4),
                project_id,
                client,
                verbose,
            )
            .await
        }
        ToolCommands::Diagnose {
            code,
            language,
            file_name,
            include_ast,
        } => {
            execute_diagnose_with_client(
                code,
                language.as_deref(),
                file_name.as_deref(),
                *include_ast,
                client,
                verbose,
            )
            .await
        }
        ToolCommands::Symbols { paths, project_id } => {
            execute_get_symbols_with_client(*project_id, paths, client, verbose).await
        }
        ToolCommands::References {
            path,
            line,
            column,
            symbol,
            context_lines,
            include_snippet,
            include_entity_info,
            project_id,
        } => {
            execute_find_references_with_client(
                client,
                LocationParams {
                    project_id: *project_id,
                    path: path.clone(),
                    line: *line,
                    column: *column,
                    symbol: symbol.clone(),
                    verbose,
                },
                *context_lines,
                *include_snippet,
                *include_entity_info,
            )
            .await
        }
        ToolCommands::Definition {
            path,
            line,
            column,
            symbol,
            include_body,
            project_id,
        } => {
            execute_goto_definition_with_client(
                client,
                LocationParams {
                    project_id: *project_id,
                    path: path.clone(),
                    line: *line,
                    column: *column,
                    symbol: symbol.clone(),
                    verbose,
                },
                *include_body,
            )
            .await
        }
        ToolCommands::KeywordSearch {
            query,
            project_id,
            top_n,
            offset,
            term_operator,
            epoch,
        } => {
            execute_keyword_search_with_client(
                client,
                &KeywordSearchParams {
                    project_id: *project_id,
                    query,
                    top_n: *top_n,
                    offset: *offset,
                    term_operator: Some(term_operator.as_str()),
                    epoch: *epoch,
                    verbose,
                },
            )
            .await
        }
        ToolCommands::Fold {
            text,
            language,
            file_name,
            max_tokens,
            mode,
        } => {
            execute_fold_with_client(
                text,
                language.as_deref(),
                file_name.as_deref(),
                *max_tokens,
                mode.as_deref(),
                client,
                verbose,
            )
            .await
        }
        ToolCommands::FoldBatch {
            items,
            languages,
            file_names,
            item_max_tokens,
            item_modes,
            language,
            max_tokens,
            mode,
            max_concurrency,
        } => {
            execute_fold_batch_with_client(
                client,
                &FoldBatchCliParams {
                    items,
                    languages,
                    file_names,
                    item_max_tokens,
                    item_modes,
                    language,
                    max_tokens,
                    mode,
                    max_concurrency: *max_concurrency,
                },
                verbose,
            )
            .await
        }
    }
}

pub(crate) struct FoldBatchCliParams<'a> {
    pub(crate) items: &'a [String],
    pub(crate) languages: &'a [String],
    pub(crate) file_names: &'a [String],
    pub(crate) item_max_tokens: &'a [usize],
    pub(crate) item_modes: &'a [String],
    pub(crate) language: &'a Option<String>,
    pub(crate) max_tokens: &'a Option<usize>,
    pub(crate) mode: &'a Option<String>,
    pub(crate) max_concurrency: Option<usize>,
}

pub(crate) struct KeywordSearchParams<'a> {
    pub(crate) project_id: i64,
    pub(crate) query: &'a str,
    pub(crate) top_n: usize,
    pub(crate) offset: usize,
    pub(crate) term_operator: Option<&'a str>,
    pub(crate) epoch: Option<i64>,
    pub(crate) verbose: bool,
}
