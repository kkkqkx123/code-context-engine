//! Wiki context export command handlers

use clap::Subcommand;

use anyhow::Result;

use crate::error::{fail, fail_client, fail_input};
use crate::output::{print_output, print_success};
use cce_api::models::{WikiContextQuery, WikiContextResponse, WikiDiffRequest, WikiFileHash};

/// Parse a diff baseline file: either a bare `[{path, content_hash}]`
/// array or a full context-package response written by `wiki context
/// --output`, whose files section carries the same hashes.
fn parse_baseline_file(raw: &str) -> Result<Vec<WikiFileHash>> {
    let value: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| fail(format!("Baseline must be JSON: {e}")))?;
    if value.is_array() {
        serde_json::from_value(value).map_err(|e| {
            fail(format!(
                "Baseline must be a JSON array of {{path, content_hash}}: {e}"
            ))
        })
    } else {
        let response: WikiContextResponse = serde_json::from_value(value).map_err(|e| {
            fail(format!(
                "Baseline must be a hash array or a wiki context response: {e}"
            ))
        })?;
        Ok(response
            .files
            .into_iter()
            .map(|file| WikiFileHash {
                path: file.path,
                content_hash: file.content_hash,
            })
            .collect())
    }
}

/// Parse the comma-separated CLI section list into wire sections.
fn parse_sections(raw: &Option<String>) -> Result<Vec<cce_api::models::WikiSection>> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let mut sections = Vec::new();
    for part in raw.split(',') {
        let label = part.trim();
        if label.is_empty() {
            continue;
        }
        sections.push(
            cce_api::models::WikiSection::parse(label)
                .ok_or_else(|| fail_input(format!("unknown wiki section '{label}'")))?,
        );
    }
    Ok(sections)
}

/// Execute wiki commands through the client abstraction.
pub async fn execute_with_client(
    cmd: &WikiCommands,
    client: &cce_client::Client,
    verbose: bool,
    format: crate::cli::OutputFormat,
) -> Result<()> {
    match cmd {
        WikiCommands::Context {
            project_id,
            external_deps_mode,
            include_snippets,
            no_mermaid,
            sections,
            module,
            files,
            file_limit,
            file_offset,
            entity_limit,
            entity_offset,
            expected_data_epoch,
            expected_relation_epoch,
            allow_cross_epoch,
            output,
        } => {
            if verbose {
                println!("Exporting wiki context package: project {project_id}");
            }
            let external_deps_mode = external_deps_mode
                .as_ref()
                .map(|raw| {
                    cce_api::models::WikiExternalDepsMode::parse(raw).ok_or_else(|| {
                        fail_input(format!(
                            "external_deps_mode must be 'symbol' or 'package', got '{raw}'"
                        ))
                    })
                })
                .transpose()?;
            let sections = parse_sections(sections)?;
            let query = WikiContextQuery {
                external_deps_mode,
                include_snippets: if *include_snippets { Some(true) } else { None },
                include_mermaid: if *no_mermaid { Some(false) } else { None },
                sections,
                module: module.clone(),
                files: files
                    .as_ref()
                    .map(|raw| {
                        raw.split(',')
                            .map(|part| part.trim().to_string())
                            .filter(|part| !part.is_empty())
                            .collect()
                    })
                    .unwrap_or_default(),
                file_limit: *file_limit,
                file_offset: *file_offset,
                entity_limit: *entity_limit,
                entity_offset: *entity_offset,
                expected_data_epoch: *expected_data_epoch,
                expected_relation_epoch: *expected_relation_epoch,
                allow_cross_epoch: Some(*allow_cross_epoch),
            };
            match client.wiki_context(*project_id, &query).await {
                Ok(response) => {
                    if let Some(path) = output {
                        let json = serde_json::to_string_pretty(&response)
                            .map_err(|e| fail(format!("Wiki context serialization failed: {e}")))?;
                        std::fs::write(path, json)
                            .map_err(|e| fail(format!("Wiki context write failed: {e}")))?;
                        print_success(&format!(
                            "Wrote wiki context package to {path} ({} files, {} entities)",
                            response.manifest.file_count, response.manifest.entity_count
                        ));
                    } else {
                        print_output(format, &response);
                    }
                }
                Err(e) => return Err(fail_client("Wiki context export failed", &e)),
            }
        }
        WikiCommands::Diff {
            project_id,
            baseline,
        } => {
            if verbose {
                println!("Computing wiki invalidation diff: project {project_id}");
            }
            let request = match baseline {
                Some(path) => {
                    let raw = std::fs::read_to_string(path)
                        .map_err(|e| fail(format!("Baseline read failed: {e}")))?;
                    WikiDiffRequest {
                        baseline: Some(parse_baseline_file(&raw)?),
                    }
                }
                None => WikiDiffRequest { baseline: None },
            };
            match client.wiki_diff(*project_id, &request).await {
                Ok(response) => {
                    if matches!(format, crate::cli::OutputFormat::Json) {
                        print_output(format, &response);
                    } else {
                        print_success(&format!(
                            "{} change(s), {} affected file(s), {} affected module(s)",
                            response.changes.len(),
                            response.affected_files.len(),
                            response.affected_modules.len()
                        ));
                        for change in &response.changes {
                            println!("  [{}] {}", change.change, change.path);
                        }
                        for module in &response.affected_modules {
                            println!("  module: {module}");
                        }
                    }
                }
                Err(e) => return Err(fail_client("Wiki diff failed", &e)),
            }
        }
    }
    Ok(())
}

/// Wiki context export operations
#[derive(Subcommand)]
pub enum WikiCommands {
    /// Export the Wiki Context Package of a project
    Context {
        /// Project ID
        #[arg(long)]
        project_id: i64,

        /// External dependency presentation mode: symbol or package
        #[arg(long)]
        external_deps_mode: Option<String>,

        /// Include short source snippets in entity entries
        #[arg(long, default_value_t = false)]
        include_snippets: bool,

        /// Omit the deterministic Mermaid graph skeletons
        #[arg(long, default_value_t = false)]
        no_mermaid: bool,

        /// Comma-separated section subset for sliced retrieval
        #[arg(long)]
        sections: Option<String>,

        /// Module label filter limiting the export to one module
        #[arg(long)]
        module: Option<String>,

        /// Comma-separated exact file paths limiting the export scope
        #[arg(long)]
        files: Option<String>,

        /// Maximum file entries returned after filtering
        #[arg(long)]
        file_limit: Option<usize>,

        /// File entries skipped after filtering
        #[arg(long)]
        file_offset: Option<usize>,

        /// Maximum entity entries returned after filtering
        #[arg(long)]
        entity_limit: Option<usize>,

        /// Entity entries skipped after filtering
        #[arg(long)]
        entity_offset: Option<usize>,

        /// Pinned data generation from a previous response; fails fast on drift
        #[arg(long)]
        expected_data_epoch: Option<i64>,

        /// Pinned relation snapshot epoch from a previous response
        #[arg(long)]
        expected_relation_epoch: Option<i64>,

        /// Allow a package spanning mismatched data/relation generations
        #[arg(long, default_value_t = false)]
        allow_cross_epoch: bool,

        /// Write the package to this JSON file instead of stdout
        #[arg(long)]
        output: Option<String>,
    },

    /// Diff baseline file hashes into a wiki page invalidation list
    Diff {
        /// Project ID
        #[arg(long)]
        project_id: i64,

        /// Baseline JSON file: array of {path, content_hash}.
        /// Omitted means the server-side baseline from the last export or diff.
        #[arg(long)]
        baseline: Option<String>,
    },
}
