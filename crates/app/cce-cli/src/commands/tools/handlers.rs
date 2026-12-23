//! Tool handlers.

use super::dispatch::*;
use super::*;

use anyhow::Result;
use colored::Colorize;

use crate::error::fail;
use crate::output::print_success;
use cce_api::models::{
    BatchFoldRequest, CompressRequest, DiagnoseRequest, FindReferencesRequest, FoldRequest,
    GetSymbolsRequest, GotoDefinitionRequest, KeywordSearchRequest, KeywordTermOperator,
};
use cce_client::Client;

pub async fn execute_compress_with_client(
    file_path: &str,
    include_entities: bool,
    include_groups: bool,
    client: &Client,
    verbose: bool,
) -> Result<()> {
    let request = CompressRequest {
        file_path: file_path.to_string(),
        include_entities,
        include_groups,
    };

    if verbose {
        println!("Compressing code...");
    }

    let response = client.compress(&request).await?;

    match (response.success, response.result) {
        (true, Some(result)) => {
            print_success(&format!(
                "Code compressed: {} ({}, {} entities requested)",
                result.file_path,
                result.language,
                if result.entities.is_some() {
                    "with"
                } else {
                    "without"
                }
            ));
            if result.from_cache {
                println!("(served from cache)");
            }
            println!();
            println!("{}", result.semantic_text);
        }
        _ => {
            let err = response
                .error
                .as_deref()
                .unwrap_or("Failed to compress code");
            return Err(fail(err));
        }
    }

    Ok(())
}

pub async fn execute_diagnose_with_client(
    code: &str,
    language: Option<&str>,
    file_name: Option<&str>,
    include_ast: bool,
    client: &Client,
    verbose: bool,
) -> Result<()> {
    let request = DiagnoseRequest {
        code: code.to_string(),
        language: language.map(|s| s.to_string()),
        file_name: file_name.map(|s| s.to_string()),
        include_ast,
    };

    if verbose {
        println!("Diagnosing code...");
    }

    let response = client.diagnose(&request).await?;

    if let (true, Some(result)) = (response.success, response.result) {
        if result.diagnostics.is_empty() {
            print_success(&format!("{}: no issues found", result.language));
        } else {
            println!("Found {} issue(s):", result.diagnostics.len());
            println!();

            for diagnostic in &result.diagnostics {
                println!(
                    "[{}] {} (line {}, col {}) [{}]",
                    diagnostic.kind.red(),
                    diagnostic.message,
                    diagnostic.position.row,
                    diagnostic.position.column,
                    diagnostic.precision,
                );
            }
        }
    } else {
        let err = response
            .error
            .as_deref()
            .unwrap_or("Failed to diagnose code");
        return Err(fail(err));
    }

    Ok(())
}

pub async fn execute_get_symbols_with_client(
    project_id: i64,
    paths: &[String],
    client: &Client,
    verbose: bool,
) -> Result<()> {
    let request = GetSymbolsRequest {
        project_id,
        paths: paths.to_vec(),
    };

    if verbose {
        println!("Getting symbols...");
    }

    let response = client.symbols(&request).await?;

    if response.success {
        let Some(result) = response.result.as_ref() else {
            return Err(fail("No data returned"));
        };

        print_success(&format!(
            "Processed {} files ({} ok, {} failed)",
            result.results.len(),
            result.success_count,
            result.fail_count
        ));
        println!();

        let mut total_symbols = 0;
        for file in &result.results {
            let Some(symbols) = file.symbols.as_ref() else {
                continue;
            };
            total_symbols += symbols.len();
            println!("{} ({} symbols)", file.path, symbols.len());

            for symbol in symbols {
                let sig = symbol
                    .detail
                    .as_ref()
                    .map(|s| format!(": {}", s))
                    .unwrap_or_default();
                println!(
                    "  [{:>5}] {:<15} {}{}",
                    symbol.line, symbol.kind, symbol.name, sig
                );
            }
        }

        if total_symbols == 0 {
            println!("No symbols found");
        }
    } else {
        let err = response.error.as_deref().unwrap_or("Failed to get symbols");
        return Err(fail(err));
    }

    Ok(())
}

pub async fn execute_find_references_with_client(
    client: &Client,
    params: LocationParams,
    context_lines: Option<usize>,
    include_snippet: Option<bool>,
    include_entity_info: Option<bool>,
) -> Result<()> {
    let request = FindReferencesRequest {
        project_id: params.project_id,
        path: params.path,
        line: params.line,
        column: params.column,
        symbol: params.symbol,
        context_lines,
        include_snippet,
        include_entity_info,
    };

    if params.verbose {
        println!("Finding references...");
    }

    let response = client.references(&request).await?;

    if response.success {
        let Some(result) = response.result.as_ref() else {
            return Err(fail("No data returned"));
        };

        print_success(&format!(
            "Found {} references in {} files",
            result.total_count, result.file_count
        ));
        println!();

        if result.total_count == 0 {
            println!("No references found");
        } else {
            for group in &result.references {
                println!("{} ({} references)", group.path, group.count);
                for reference in &group.references {
                    println!(
                        "  {}:{}:{}",
                        reference.path, reference.line, reference.column
                    );

                    if let Some(ref snippet) = reference.snippet {
                        for line in snippet.lines().take(3) {
                            println!("    {}", line);
                        }
                    }
                }
            }
        }
    } else {
        let err = response
            .error
            .as_deref()
            .unwrap_or("Failed to find references");
        return Err(fail(err));
    }

    Ok(())
}

pub async fn execute_goto_definition_with_client(
    client: &Client,
    params: LocationParams,
    include_body: bool,
) -> Result<()> {
    let request = GotoDefinitionRequest {
        project_id: params.project_id,
        path: params.path,
        line: params.line,
        column: params.column,
        symbol: params.symbol,
        include_body,
    };

    if params.verbose {
        println!("Finding definition...");
    }

    let response = client.definition(&request).await?;

    if response.success {
        let Some(result) = response.result.as_ref() else {
            return Err(fail("No data returned"));
        };

        if result.definitions.is_empty() {
            println!("Definition not found");
        } else {
            for def in &result.definitions {
                print_success(&format!(
                    "Definition found: {}:{} ({})",
                    def.location.path, def.location.line, def.name
                ));
                println!();

                if !def.signature.is_empty() {
                    println!("Signature: {}", def.signature);
                }
            }
        }
    } else {
        let err = response
            .error
            .as_deref()
            .unwrap_or("Failed to find definition");
        return Err(fail(err));
    }

    Ok(())
}

pub async fn execute_keyword_search_with_client(
    client: &Client,
    params: &KeywordSearchParams<'_>,
) -> Result<()> {
    let operator = match params.term_operator.map(str::to_ascii_lowercase).as_deref() {
        Some("and") => KeywordTermOperator::And,
        _ => KeywordTermOperator::Or,
    };
    let request = KeywordSearchRequest {
        query: params.query.to_string(),
        top_n: params.top_n,
        project_id: params.project_id,
        epoch: params.epoch,
        offset: params.offset,
        term_operator: operator,
    };

    if params.verbose {
        println!("Keyword searching: {}", params.query);
    }

    let response = client.keyword_search(&request).await?;

    if let (true, Some(result)) = (response.success, response.result) {
        print_success(&format!("Found {} results", result.returned));
        println!();

        if result.results.is_empty() {
            println!("No results found");
        } else {
            for (i, item) in result.results.iter().enumerate() {
                println!(
                    "  {:>3}. {} (score: {:.4})",
                    i + 1,
                    item.file_path,
                    item.score
                );
                println!(
                    "       {} (L{}-L{})",
                    item.title, item.start_line, item.end_line
                );
            }
        }
    } else {
        let err = response.error.as_deref().unwrap_or("Unknown error");
        return Err(fail(format!("Keyword search failed: {}", err)));
    }

    Ok(())
}

pub async fn execute_fold_with_client(
    text: &str,
    language: Option<&str>,
    file_name: Option<&str>,
    max_tokens: Option<usize>,
    mode: Option<&str>,
    client: &Client,
    verbose: bool,
) -> Result<()> {
    let request = FoldRequest {
        text: text.to_string(),
        language: language.map(str::to_string),
        file_name: file_name.map(str::to_string),
        max_tokens,
        mode: mode.map(str::to_string),
    };
    if verbose {
        println!("Folding file...");
    }
    let response = client.fold(&request).await?;
    if response.success {
        print_success("Fold completed");
        println!();
        println!("{}", response.folded_text);
    } else {
        return Err(fail("Fold failed"));
    }
    Ok(())
}

pub async fn execute_fold_batch_with_client(
    client: &Client,
    params: &FoldBatchCliParams<'_>,
    verbose: bool,
) -> Result<()> {
    let request_items = params
        .items
        .iter()
        .enumerate()
        .map(|(index, text)| cce_api::models::BatchFoldItem {
            id: index.to_string(),
            text: text.clone(),
            language: params.languages.get(index).cloned(),
            file_name: params.file_names.get(index).cloned(),
            max_tokens: params.item_max_tokens.get(index).copied(),
            mode: params.item_modes.get(index).cloned(),
        })
        .collect();
    let request = BatchFoldRequest {
        items: request_items,
        language: params.language.clone(),
        max_tokens: *params.max_tokens,
        mode: params.mode.clone(),
        max_concurrency: params.max_concurrency,
    };
    if verbose {
        println!("Folding {} files...", params.items.len());
    }
    let response = client.fold_batch(&request).await?;
    print_success(&format!("Folded {} files", response.results.len()));
    Ok(())
}
