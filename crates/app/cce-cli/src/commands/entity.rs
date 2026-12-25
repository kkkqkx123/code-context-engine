//! Entity command handlers

use clap::Subcommand;

use anyhow::Result;

use crate::error::fail_input;
use crate::output::{print_output, print_success, truncate};
use cce_api::models::{
    CallChainDirection, CallPathQuery, EntityRelationQuery, EntitySearchRequest,
};
use cce_client::Client;

pub async fn execute_with_client(
    cmd: &EntityCommands,
    client: &Client,
    verbose: bool,
    format: crate::cli::OutputFormat,
) -> Result<()> {
    match cmd {
        EntityCommands::Function { id, project_id } => {
            get_function(client, *project_id, id, verbose).await
        }
        EntityCommands::Calls {
            id,
            project_id,
            offset,
            limit,
            exclude_tests,
            directory_prefix,
            excluded_files,
            domains,
            include_external,
        } => {
            let filter = RelationFilterArgs {
                max_depth: 1,
                offset: *offset,
                limit: *limit,
                exclude_tests: *exclude_tests,
                directory_prefix: directory_prefix.clone(),
                excluded_files: excluded_files.clone(),
                domains: domains.clone(),
                include_external: *include_external,
            };
            get_function_calls(client, *project_id, id, &filter, verbose).await
        }
        EntityCommands::Callers {
            id,
            project_id,
            offset,
            limit,
            exclude_tests,
            directory_prefix,
            excluded_files,
            domains,
            include_external,
        } => {
            let filter = RelationFilterArgs {
                max_depth: 1,
                offset: *offset,
                limit: *limit,
                exclude_tests: *exclude_tests,
                directory_prefix: directory_prefix.clone(),
                excluded_files: excluded_files.clone(),
                domains: domains.clone(),
                include_external: *include_external,
            };
            get_function_callers(client, *project_id, id, &filter, verbose).await
        }
        EntityCommands::CallChain {
            id,
            direction,
            max_depth,
            offset,
            limit,
            exclude_tests,
            directory_prefix,
            excluded_files,
            domains,
            include_external,
            project_id,
        } => {
            let filter = RelationFilterArgs {
                max_depth: *max_depth,
                offset: *offset,
                limit: *limit,
                exclude_tests: *exclude_tests,
                directory_prefix: directory_prefix.clone(),
                excluded_files: excluded_files.clone(),
                domains: domains.clone(),
                include_external: *include_external,
            };
            let direction = parse_direction(direction)?;
            get_call_chain(client, *project_id, id, direction, &filter, verbose).await
        }
        EntityCommands::CallPath {
            from,
            to,
            depth,
            project_id,
        } => get_call_path(client, *project_id, from, to, *depth, verbose).await,
        EntityCommands::Inheritance { id, project_id } => {
            get_class_inheritance(client, *project_id, id, verbose).await
        }
        EntityCommands::Implementations { id, project_id } => {
            get_class_implementations(client, *project_id, id, verbose).await
        }
        EntityCommands::Search {
            query,
            project_id,
            project_path,
            limit,
            kind,
        } => {
            let search = EntitySearchParams {
                query,
                project_id: *project_id,
                project_path: project_path.clone(),
                limit: *limit,
                kind,
            };
            search_entities(client, &search, verbose, format).await
        }
    }
}

struct RelationFilterArgs {
    max_depth: usize,
    offset: Option<usize>,
    limit: usize,
    exclude_tests: Option<bool>,
    directory_prefix: Option<String>,
    excluded_files: Option<String>,
    domains: Option<String>,
    include_external: Option<bool>,
}

struct EntitySearchParams<'a> {
    query: &'a str,
    project_id: Option<i64>,
    project_path: Option<String>,
    limit: usize,
    kind: &'a Option<String>,
}

fn parse_direction(raw: &str) -> Result<CallChainDirection> {
    match raw {
        "out" => Ok(CallChainDirection::Out),
        "in" => Ok(CallChainDirection::In),
        other => Err(fail_input(format!(
            "direction must be 'out' (callees) or 'in' (callers), got '{other}'"
        ))),
    }
}

/// Resolve the entity-search project locally: an explicit id wins,
/// otherwise the root path is matched against the registered projects.
async fn resolve_search_project(
    client: &Client,
    project_id: Option<i64>,
    project_path: &Option<String>,
) -> Result<i64> {
    if let Some(id) = project_id.filter(|id| *id > 0) {
        return Ok(id);
    }
    if let Some(path) = project_path {
        let projects = client.list_projects().await?;
        if let Some(found) = projects.projects.iter().find(|p| &p.root_path == path) {
            return Ok(found.project_id);
        }
        return Err(fail_input(format!(
            "no registered project with root path '{path}'"
        )));
    }
    Err(fail_input(
        "entity search requires --project-id or --project-path",
    ))
}

fn split_cli_list(raw: &Option<String>) -> Vec<String> {
    raw.as_ref()
        .map(|value| {
            value
                .split(',')
                .map(|part| part.trim().to_string())
                .filter(|part| !part.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Wire parameters shared by the callee/caller listings and call chain.
fn relation_params(
    filter: &RelationFilterArgs,
    direction: CallChainDirection,
) -> EntityRelationQuery {
    EntityRelationQuery {
        direction,
        max_depth: filter.max_depth,
        offset: filter.offset.unwrap_or(0),
        limit: filter.limit,
        exclude_tests: filter.exclude_tests.unwrap_or(false),
        directory_prefix: filter.directory_prefix.clone(),
        excluded_files: split_cli_list(&filter.excluded_files),
        domains: split_cli_list(&filter.domains),
        include_external: filter.include_external.unwrap_or(false),
    }
}

async fn get_function(
    client: &Client,
    project_id: i64,
    function_id: &str,
    verbose: bool,
) -> Result<()> {
    if verbose {
        println!("Fetching function: {}", function_id);
    }

    let response = client.function_detail(project_id, function_id).await?;

    {
        let func = &response.function;
        print_success(&format!("Function: {}", func.name));
        println!();
        println!("  ID:           {}", func.id);
        println!("  Signature:    {}", func.signature);
        println!("  File:         {}", func.file_path);
        println!("  Lines:        {}-{}", func.start_line, func.end_line);

        if let Some(ref doc) = func.doc_comment {
            println!("  Doc comment:  {}", truncate(doc, 80));
        }
    }

    Ok(())
}

async fn get_function_calls(
    client: &Client,
    project_id: i64,
    function_id: &str,
    filter: &RelationFilterArgs,
    verbose: bool,
) -> Result<()> {
    if verbose {
        println!("Fetching function calls: {}", function_id);
    }

    let response = client
        .function_calls(
            project_id,
            function_id,
            &relation_params(filter, CallChainDirection::Out),
        )
        .await?;

    {
        print_success(&format!(
            "Function {} calls {} functions",
            response.function_name,
            response.page.total.unwrap_or(response.callees.len())
        ));
        println!();

        if response.callees.is_empty() {
            println!("No calls found");
        } else {
            for callee in &response.callees {
                println!(
                    "  -> {} (L{}) [{}]",
                    callee.function_name,
                    callee.call_line.unwrap_or(0),
                    truncate(callee.file_path.as_deref().unwrap_or("<external>"), 40)
                );
            }
        }
    }

    Ok(())
}

async fn get_function_callers(
    client: &Client,
    project_id: i64,
    function_id: &str,
    filter: &RelationFilterArgs,
    verbose: bool,
) -> Result<()> {
    if verbose {
        println!("Fetching function callers: {}", function_id);
    }

    let response = client
        .function_callers(
            project_id,
            function_id,
            &relation_params(filter, CallChainDirection::In),
        )
        .await?;

    {
        print_success(&format!(
            "Function {} is called by {} functions",
            response.function_name,
            response.page.total.unwrap_or(response.callers.len())
        ));
        println!();

        if response.callers.is_empty() {
            println!("No callers found");
        } else {
            for caller in &response.callers {
                println!(
                    "  <- {} (L{}) [{}]",
                    caller.function_name,
                    caller.call_line.unwrap_or(0),
                    truncate(caller.file_path.as_deref().unwrap_or("<external>"), 40)
                );
            }
        }
    }

    Ok(())
}

async fn get_call_chain(
    client: &Client,
    project_id: i64,
    function_id: &str,
    direction: CallChainDirection,
    filter: &RelationFilterArgs,
    verbose: bool,
) -> Result<()> {
    if verbose {
        println!(
            "Fetching call chain for: {} (direction: {})",
            function_id, direction
        );
    }

    let response = client
        .call_chain(project_id, function_id, &relation_params(filter, direction))
        .await?;

    {
        print_success(&format!(
            "Call chain for {} ({}):",
            response.function_name, response.direction
        ));
        println!();

        if response.call_chain.is_empty() {
            println!("No call chain found");
        } else {
            for node in &response.call_chain {
                let indent = "  ".repeat(node.depth);
                println!(
                    "{}{} {} [{}]",
                    indent,
                    if node.relation_type == "caller" {
                        "<-"
                    } else {
                        "->"
                    },
                    node.function_name,
                    truncate(node.file_path.as_deref().unwrap_or("<external>"), 40)
                );
            }
        }
    }

    Ok(())
}

async fn get_call_path(
    client: &Client,
    project_id: i64,
    from: &str,
    to: &str,
    depth: usize,
    verbose: bool,
) -> Result<()> {
    if verbose {
        println!(
            "Finding call path: {} -> {} (max depth: {})",
            from, to, depth
        );
    }

    let query = CallPathQuery {
        start_id: from.to_string(),
        end_id: to.to_string(),
        max_depth: depth,
    };
    let response = client.call_path(project_id, &query).await?;

    {
        if response.path_found {
            print_success(&format!(
                "Path found from {} to {} (length: {})",
                response.start_function_id, response.end_function_id, response.path_length
            ));
            println!();

            for (i, node) in response.path.iter().enumerate() {
                println!(
                    "{}. {} [{}]",
                    i + 1,
                    node.function_name,
                    truncate(node.file_path.as_deref().unwrap_or("<external>"), 40)
                );
            }
        } else {
            println!("No path found between {} and {}", from, to);
        }
    }

    Ok(())
}

async fn get_class_inheritance(
    client: &Client,
    project_id: i64,
    class_id: &str,
    verbose: bool,
) -> Result<()> {
    if verbose {
        println!("Fetching class inheritance: {}", class_id);
    }

    let response = client.class_inheritance(project_id, class_id).await?;

    {
        print_success(&format!("Class: {}", response.class_name));
        println!();

        if !response.base_classes.is_empty() {
            println!("Base classes:");
            for base in &response.base_classes {
                println!(
                    "  ^ {} (depth: {}) [{}]",
                    base.class_name,
                    base.depth,
                    truncate(&base.file_path, 40)
                );
            }
        }

        if !response.derived_classes.is_empty() {
            println!("Derived classes:");
            for derived in &response.derived_classes {
                println!(
                    "  v {} (depth: {}) [{}]",
                    derived.class_name,
                    derived.depth,
                    truncate(&derived.file_path, 40)
                );
            }
        }

        if response.base_classes.is_empty() && response.derived_classes.is_empty() {
            println!("No inheritance relationships found");
        }
    }

    Ok(())
}

async fn get_class_implementations(
    client: &Client,
    project_id: i64,
    class_id: &str,
    verbose: bool,
) -> Result<()> {
    if verbose {
        println!("Fetching class implementations: {}", class_id);
    }

    let response = client.class_implementations(project_id, class_id).await?;

    {
        print_success(&format!("Class: {}", response.class_name));
        println!();

        if !response.implemented_interfaces.is_empty() {
            println!("Implemented interfaces:");
            for iface in &response.implemented_interfaces {
                println!(
                    "  implements {} [{}]",
                    iface.interface_name,
                    truncate(&iface.file_path, 40)
                );
            }
        }

        if !response.implementing_classes.is_empty() {
            println!("Implementing classes:");
            for class in &response.implementing_classes {
                println!(
                    "  implemented by {} [{}]",
                    class.class_name,
                    truncate(&class.file_path, 40)
                );
            }
        }

        if response.implemented_interfaces.is_empty() && response.implementing_classes.is_empty() {
            println!("No implementation relationships found");
        }
    }

    Ok(())
}

async fn search_entities(
    client: &Client,
    search: &EntitySearchParams<'_>,
    verbose: bool,
    format: crate::cli::OutputFormat,
) -> Result<()> {
    let project_id =
        resolve_search_project(client, search.project_id, &search.project_path).await?;
    let request = EntitySearchRequest {
        query: search.query.to_string(),
        project_id,
        limit: search.limit,
        kinds: search
            .kind
            .as_ref()
            .map(|kind| vec![kind.clone()])
            .unwrap_or_default(),
    };

    if verbose {
        println!("Searching entities: {}", search.query);
    }

    let response = client.entity_search(&request).await?;

    if matches!(format, crate::cli::OutputFormat::Json) {
        print_output(format, &response);
    } else {
        print_success(&format!("Found {} entities", response.page.returned));
        println!();

        if response.items.is_empty() {
            println!("No results found");
        } else {
            for (i, item) in response.items.iter().enumerate() {
                let file_info = if let (Some(start), Some(end)) = (item.start_line, item.end_line) {
                    format!(" L{}-L{}", start, end)
                } else {
                    String::new()
                };

                let sig = item
                    .signature
                    .as_ref()
                    .map(|s| format!(" ({})", s))
                    .unwrap_or_default();

                println!(
                    "  {:>3}. [{:<12}] {}{}{}",
                    i + 1,
                    item.kind,
                    item.name,
                    sig,
                    file_info
                );
            }
        }

        println!();
        println!("  Elapsed: {}ms", response.elapsed_ms);
    }

    Ok(())
}

/// Entity commands
#[derive(Subcommand)]
pub enum EntityCommands {
    /// Get function details
    Function {
        /// Function ID
        id: String,

        /// Project ID
        #[arg(long)]
        project_id: i64,
    },

    /// Get function calls (callees)
    Calls {
        /// Function ID
        id: String,

        /// Project ID
        #[arg(long)]
        project_id: i64,

        /// Pagination offset
        #[arg(long)]
        offset: Option<usize>,

        /// Pagination limit
        #[arg(long, default_value = "20")]
        limit: usize,

        /// Exclude entities located in test files
        #[arg(long)]
        exclude_tests: Option<bool>,

        /// Keep only entities under this directory prefix
        #[arg(long)]
        directory_prefix: Option<String>,

        /// Exact file paths to exclude (comma-separated)
        #[arg(long)]
        excluded_files: Option<String>,

        /// Keep only relations in these coarse domains (comma-separated)
        #[arg(long)]
        domains: Option<String>,

        /// Whether relations pointing outside the project are kept
        #[arg(long)]
        include_external: Option<bool>,
    },

    /// Get function callers
    Callers {
        /// Function ID
        id: String,

        /// Project ID
        #[arg(long)]
        project_id: i64,

        /// Pagination offset
        #[arg(long)]
        offset: Option<usize>,

        /// Pagination limit
        #[arg(long, default_value = "20")]
        limit: usize,

        /// Exclude entities located in test files
        #[arg(long)]
        exclude_tests: Option<bool>,

        /// Keep only entities under this directory prefix
        #[arg(long)]
        directory_prefix: Option<String>,

        /// Exact file paths to exclude (comma-separated)
        #[arg(long)]
        excluded_files: Option<String>,

        /// Keep only relations in these coarse domains (comma-separated)
        #[arg(long)]
        domains: Option<String>,

        /// Whether relations pointing outside the project are kept
        #[arg(long)]
        include_external: Option<bool>,
    },

    /// Get call chain
    CallChain {
        /// Function ID
        id: String,

        /// Direction: out (callees) or in (callers)
        #[arg(short, long, default_value = "out")]
        direction: String,

        /// Maximum traversal depth
        #[arg(long, default_value = "3")]
        max_depth: usize,

        /// Pagination offset
        #[arg(long)]
        offset: Option<usize>,

        /// Pagination limit
        #[arg(long, default_value = "20")]
        limit: usize,

        /// Exclude entities located in test files
        #[arg(long)]
        exclude_tests: Option<bool>,

        /// Keep only entities under this directory prefix
        #[arg(long)]
        directory_prefix: Option<String>,

        /// Exact file paths to exclude (comma-separated)
        #[arg(long)]
        excluded_files: Option<String>,

        /// Keep only relations in these coarse domains (comma-separated)
        #[arg(long)]
        domains: Option<String>,

        /// Whether relations pointing outside the project are kept
        #[arg(long)]
        include_external: Option<bool>,

        /// Project ID
        #[arg(long)]
        project_id: i64,
    },

    /// Find call path between two functions
    CallPath {
        /// Start function ID
        #[arg(long)]
        from: String,

        /// End function ID
        #[arg(long)]
        to: String,

        /// Maximum search depth
        #[arg(long, default_value = "10")]
        depth: usize,

        /// Project ID
        #[arg(long)]
        project_id: i64,
    },

    /// Get class inheritance
    Inheritance {
        /// Class ID
        id: String,

        /// Project ID
        #[arg(long)]
        project_id: i64,
    },

    /// Get class implementations
    Implementations {
        /// Class ID
        id: String,

        /// Project ID
        #[arg(long)]
        project_id: i64,
    },

    /// Search entities (FTS5 full-text search)
    Search {
        /// Search query
        query: String,

        /// Project ID (optional)
        #[arg(long)]
        project_id: Option<i64>,

        /// Project root path (optional if project-id is provided)
        #[arg(long)]
        project_path: Option<String>,

        /// Maximum number of results
        #[arg(short, long, default_value = "20")]
        limit: usize,

        /// Filter by entity kind (optional)
        #[arg(long)]
        kind: Option<String>,
    },
}
