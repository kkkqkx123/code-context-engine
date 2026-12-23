//! Batch compression command handler
//!
//! Compresses multiple code files in a single request.

use anyhow::Result;

use crate::error::{fail_client, fail_input};
use crate::output::print_success;
use cce_api::models::BatchCompressRequest;
use cce_client::Client;

pub async fn execute_with_client(
    file_paths: &[String],
    include_entities: bool,
    include_groups: bool,
    max_concurrency: usize,
    project_id: Option<i64>,
    client: &Client,
    verbose: bool,
) -> Result<()> {
    if verbose {
        println!("Compressing {} files...", file_paths.len());
    }

    // Validate input
    if file_paths.is_empty() {
        return Err(fail_input(
            "Must provide at least one file path to compress",
        ));
    }

    let project_id = project_id.filter(|id| *id > 0).ok_or_else(|| {
        fail_input("batch-compress requires a positive project id (-P/--project-id)")
    })?;
    let request = BatchCompressRequest {
        project_id,
        file_paths: file_paths.to_vec(),
        include_entities: Some(include_entities),
        include_groups: Some(include_groups),
        max_concurrency,
    };

    match client.compress_batch(&request).await {
        Ok(response) => {
            let total = response.successes.len() + response.failures.len();
            print_success(&format!(
                "Batch compression completed: {} succeeded, {} failed ({} total)",
                response.successes.len(),
                response.failures.len(),
                total,
            ));
            println!();

            // Display successes
            if !response.successes.is_empty() {
                println!("Successful:");
                for (i, entry) in response.successes.iter().enumerate() {
                    println!("  {}. {}", i + 1, entry.path);
                    println!("     Language: {}", entry.result.language);
                    if entry.result.from_cache {
                        println!("     (served from cache)");
                    }
                    println!();
                    println!("     Compressed text:");
                    for line in entry.result.semantic_text.lines() {
                        println!("     {}", line);
                    }
                }
            }

            // Display failures
            if !response.failures.is_empty() {
                if !response.successes.is_empty() {
                    println!();
                }
                println!("Failed:");
                for (i, entry) in response.failures.iter().enumerate() {
                    println!(
                        "  {}. {} - [{}] {}",
                        i + 1,
                        entry.path,
                        entry.error.code,
                        entry.error.message
                    );
                }
            }
        }
        Err(e) => return Err(fail_client("Failed to compress files", &e)),
    }

    Ok(())
}
