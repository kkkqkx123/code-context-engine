//! Stale NL document cleanup.

use std::collections::HashSet;

use cce_export::NlDocumentExporter;

use crate::error::OrchestratorError;

/// directories (`.export-backup-*`) and temporary files are left untouched.
pub(crate) async fn remove_stale_documents(
    exporter: &NlDocumentExporter,
    kept_sources: &HashSet<String>,
) -> Result<usize, OrchestratorError> {
    let output_dir = exporter.config().output_dir();
    let mut files = Vec::new();
    collect_export_documents(&output_dir, &mut files).await?;

    let mut removed = 0usize;
    let mut failed = 0usize;
    for path in files {
        let Some(rel) = path.strip_prefix(&output_dir).ok() else {
            continue;
        };
        // Output naming is `<relative_source_path>.md`; stripping the final
        // `.md` extension recovers the source path (e.g. `src/a.rs.md` ->
        // `src/a.rs`).
        let source_rel = rel.with_extension("").to_string_lossy().into_owned();
        if kept_sources.contains(&source_rel) {
            continue;
        }
        match tokio::fs::remove_file(&path).await {
            Ok(()) => {
                removed += 1;
            }
            Err(error) => {
                failed += 1;
                tracing::warn!(
                    path = %path.display(),
                    error = %error,
                    "Failed to remove stale NL document"
                );
            }
        }
    }
    if failed > 0 {
        return Err(OrchestratorError::index(
            "export_stale_cleanup",
            format!("failed to remove {failed} stale NL documents"),
        ));
    }
    Ok(removed)
}

/// Recursively collect `.md` export documents under `dir`, skipping backup
/// directories left over from the hot-update export lifecycle.
///
/// Uses an explicit stack to avoid recursive `async fn` futures.
async fn collect_export_documents(
    dir: &std::path::Path,
    out: &mut Vec<std::path::PathBuf>,
) -> Result<(), OrchestratorError> {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let mut entries = match tokio::fs::read_dir(&current).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(OrchestratorError::index(
                    "nl_document_cleanup",
                    format!(
                        "Failed to read export output dir {}: {error}",
                        current.display()
                    ),
                ));
            }
        };
        while let Some(entry) = entries.next_entry().await.map_err(|error| {
            OrchestratorError::index(
                "nl_document_cleanup",
                format!("Failed to read export dir entry: {error}"),
            )
        })? {
            let path = entry.path();
            let is_backup_dir = path
                .file_name()
                .map(|name| name.to_string_lossy().starts_with(".export-backup-"))
                .unwrap_or(false);
            if path.is_dir() {
                if !is_backup_dir {
                    stack.push(path);
                }
            } else if path.extension().map(|ext| ext == "md").unwrap_or(false) {
                out.push(path);
            }
        }
    }
    Ok(())
}
