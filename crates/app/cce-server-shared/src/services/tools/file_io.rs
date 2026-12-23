//! Project file reading.

use super::error::*;
use cce_utils::file::read_file_to_utf8_async;
use std::path::PathBuf;

use crate::context::SharedContext;

#[derive(Debug, Clone)]
pub struct ReadFileView {
    /// Project-relative path as requested.
    pub path: String,
    /// 1-based first returned line.
    pub start_line: usize,
    /// 1-based last returned line.
    pub end_line: usize,
    /// Total lines of the file.
    pub total_lines: usize,
    pub lines: Vec<String>,
    /// Whether further lines exist beyond the window.
    pub truncated: bool,
}

/// Default lines returned by `read_file`.
pub const READ_FILE_DEFAULT_LINES: usize = 200;
/// Hard cap on lines returned by `read_file`.
pub const READ_FILE_MAX_LINES: usize = 2000;

/// Validate a project-relative path with cheap, IO-free checks: reject empty
/// paths, absolute paths, and parent-directory traversal. Kept pure so the
/// guards are unit-testable without a filesystem.
pub(crate) fn validate_project_relative_path(relative: &str) -> Result<(), ToolsServiceError> {
    let rel = std::path::Path::new(relative);
    if relative.trim().is_empty() {
        return Err(ToolsServiceError::InvalidInput(
            "File path cannot be empty".to_string(),
        ));
    }
    if rel.is_absolute() {
        return Err(ToolsServiceError::InvalidInput(
            "File path must be project-relative".to_string(),
        ));
    }
    if rel
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err(ToolsServiceError::InvalidInput(
            "File path must not traverse parent directories".to_string(),
        ));
    }
    Ok(())
}

/// Whether `path` sits inside `root` by path-component comparison. Using
/// components (not string prefixes) avoids treating `/a/project2` as a child
/// of `/a/project`.
pub(crate) fn path_is_within(path: &std::path::Path, root: &std::path::Path) -> bool {
    let mut path_parts = path.components();
    let mut root_parts = root.components();
    loop {
        match root_parts.next() {
            Some(root_part) => {
                if path_parts.next() != Some(root_part) {
                    return false;
                }
            }
            None => return path_parts.next().is_some() || path == root,
        }
    }
}

/// Resolve a project-relative path inside the project root. Both the root and
/// the target are canonicalized so a symlink inside the project cannot escape
/// to a path outside the root.
pub(crate) async fn resolve_project_file(
    root: &str,
    relative: &str,
) -> Result<PathBuf, ToolsServiceError> {
    validate_project_relative_path(relative)?;
    let joined = std::path::Path::new(root).join(relative);
    let canonical_root = tokio::fs::canonicalize(root).await.map_err(|error| {
        ToolsServiceError::Execution(format!("unable to resolve project root: {error}"))
    })?;
    let canonical_target = tokio::fs::canonicalize(&joined).await.map_err(|error| {
        ToolsServiceError::Execution(format!("unable to resolve file: {error}"))
    })?;
    if !path_is_within(&canonical_target, &canonical_root) {
        return Err(ToolsServiceError::InvalidInput(
            "File path resolves outside the project root".to_string(),
        ));
    }
    Ok(canonical_target)
}

/// Resolve the canonicalizable root path of a registered project.
pub(crate) async fn resolve_project_root(
    state: &SharedContext,
    project_id: i64,
) -> Result<String, ToolsServiceError> {
    if project_id <= 0 {
        return Err(ToolsServiceError::InvalidInput(
            "project_id must be positive".to_string(),
        ));
    }
    state
        .engine
        .project_registry()
        .get_or_load(project_id)
        .await
        .map(|entry| entry.metadata.root_path.clone())
        .map_err(|error| match error {
            cce_config::project_registry::RegistryError::ProjectNotFound(id) => {
                ToolsServiceError::ProjectNotFound(format!("project {id} is not registered"))
            }
            other => ToolsServiceError::Execution(format!("unable to load project: {other}")),
        })
}

/// Read a bounded, line-numbered window of one project source file.
///
/// `start_line` is the 1-based first line (default 1); `limit` must be in
/// `1..=READ_FILE_MAX_LINES` (default [`READ_FILE_DEFAULT_LINES`]). The read is
/// path-guarded to the project root so callers cannot escape the repository.
pub async fn read_file(
    state: &SharedContext,
    project_id: i64,
    path: &str,
    start_line: Option<usize>,
    limit: Option<usize>,
) -> Result<ReadFileView, ToolsServiceError> {
    let root = resolve_project_root(state, project_id).await?;
    if let Some(lines) = limit
        && (lines == 0 || lines > READ_FILE_MAX_LINES)
    {
        return Err(ToolsServiceError::InvalidInput(format!(
            "limit must be between 1 and {READ_FILE_MAX_LINES}"
        )));
    }
    let first = match start_line {
        Some(0) => {
            return Err(ToolsServiceError::InvalidInput(
                "start_line must be at least 1".to_string(),
            ));
        }
        Some(line) => line,
        None => 1,
    };
    let full = resolve_project_file(&root, path).await?;
    let content = read_file_to_utf8_async(&full)
        .await
        .map_err(|error| ToolsServiceError::Execution(format!("unable to read file: {error}")))?;
    let total_lines = content.lines().count();
    let take = limit.unwrap_or(READ_FILE_DEFAULT_LINES);
    let lines: Vec<String> = content
        .lines()
        .skip(first - 1)
        .take(take)
        .map(str::to_string)
        .collect();
    let start_line = if lines.is_empty() && total_lines > 0 {
        total_lines
    } else {
        first
    };
    let end_line = start_line + lines.len().saturating_sub(1);
    let truncated = first + lines.len() <= total_lines && lines.len() == take;
    Ok(ReadFileView {
        path: path.to_string(),
        start_line,
        end_line,
        total_lines,
        lines,
        truncated,
    })
}

#[cfg(test)]
mod path_guard_tests {
    use super::*;

    #[test]
    pub(crate) fn validate_rejects_empty_absolute_and_parent_paths() {
        assert!(validate_project_relative_path("").is_err());
        assert!(validate_project_relative_path("   ").is_err());
        assert!(validate_project_relative_path("/etc/passwd").is_err());
        assert!(validate_project_relative_path("../secret").is_err());
        assert!(validate_project_relative_path("src/../../secret").is_err());
        assert!(validate_project_relative_path("src/main.rs").is_ok());
    }

    #[test]
    pub(crate) fn path_is_within_uses_component_boundaries() {
        let root = std::path::Path::new("/a/project");
        assert!(path_is_within(
            std::path::Path::new("/a/project/src/main.rs"),
            root
        ));
        assert!(path_is_within(root, root));
        assert!(!path_is_within(
            std::path::Path::new("/a/project2/secret"),
            root
        ));
        assert!(!path_is_within(std::path::Path::new("/a/other/file"), root));
    }

    #[tokio::test]
    pub(crate) async fn resolve_rejects_symlink_escaping_project_root() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().expect("temp dir created");
        let root = temp.path().join("project");
        let outside = temp.path().join("outside");
        std::fs::create_dir(&root).expect("root created");
        std::fs::create_dir(&outside).expect("outside created");
        std::fs::write(outside.join("secret.txt"), "secret").expect("file written");
        symlink(&outside, root.join("link")).expect("symlink created");

        let result =
            resolve_project_file(root.to_str().expect("root is utf8"), "link/secret.txt").await;
        assert!(result.is_err(), "symlink escape must be rejected");
    }

    #[tokio::test]
    pub(crate) async fn resolve_accepts_file_inside_project_root() {
        let temp = tempfile::tempdir().expect("temp dir created");
        let root = temp.path().join("project");
        std::fs::create_dir(&root).expect("root created");
        std::fs::write(root.join("main.rs"), "fn main() {}").expect("file written");

        let resolved = resolve_project_file(root.to_str().expect("root is utf8"), "main.rs")
            .await
            .expect("in-project file resolves");
        assert!(resolved.ends_with("main.rs"));
    }
}
