//! Indexing commands: full pass, incremental update, single-file parse and
//! summary generation.
//!
//! The full pass and the summary run on the long-task budget inside the
//! client; the single-file parse is interactive. The panel never sets a
//! timeout of its own.

use cce_api::models::{
    IncrementalIndexRequest, IncrementalIndexResponse, IndexResponse, IndexStatsResponse,
    ParseRequest, ParseResponse, ProjectConfig, SummaryRequest, SummaryResponse,
    UpdateProjectRequest,
};
use cce_client::{Client, ClientError};
use gpui_kit::{App, Task};

use crate::runtime;

/// Index settings taken from the project record.
///
/// The web console treats the project record as the single source of truth for
/// what a project contains. The desktop used to send empty exclusions and a
/// hard-coded `respect_gitignore`, so "index this project" could sweep in
/// directories the record excludes and produce an index the web side never
/// sees. Defaults now come from the record; the panel only supplies overrides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexDefaults {
    pub path: String,
    pub extensions: Vec<String>,
    pub exclude_dirs: Vec<String>,
    pub respect_gitignore: bool,
    pub ignore_patterns: Vec<String>,
}

impl IndexDefaults {
    /// `None` when the record has no root: a project without a root cannot be
    /// indexed at all, and guessing a path is exactly the old bug.
    pub fn from_record(project: &ProjectConfig) -> Option<Self> {
        let path = project.root_path.trim();
        if path.is_empty() {
            return None;
        }
        Some(Self {
            path: path.to_string(),
            extensions: project.extensions.clone(),
            exclude_dirs: project.exclude_dirs.clone(),
            respect_gitignore: project.respect_gitignore,
            ignore_patterns: project.ignore_patterns.clone(),
        })
    }
}

/// Panel-supplied replacements for the record's defaults.
///
/// Every field is optional on purpose: `None` means "use the record", so an
/// untouched field can never clear an exclusion the record declares.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexOverrides {
    pub path: Option<String>,
    pub extensions: Option<Vec<String>>,
    pub exclude_dirs: Option<Vec<String>>,
    pub respect_gitignore: Option<bool>,
    pub ignore_patterns: Option<Vec<String>>,
}

/// Full index pass with the project record as the source of truth.
pub fn full(
    cx: &App,
    client: Client,
    project_id: i64,
    overrides: IndexOverrides,
) -> Task<Result<IndexResponse, ClientError>> {
    runtime::spawn(cx, async move {
        let list = client.list_projects().await?;
        let record = list
            .projects
            .iter()
            .find(|project| record_matches(project, project_id));
        let Some(record) = record else {
            return Err(refused(
                project_id,
                "PROJECT_NOT_FOUND",
                format!("no project record for id {project_id}"),
            ));
        };
        let Some(defaults) = IndexDefaults::from_record(record) else {
            return Err(refused(
                project_id,
                "PROJECT_ROOT_MISSING",
                format!("project {project_id} has no root path to index"),
            ));
        };
        if let Some(path) = &overrides.path
            && path.trim() != defaults.path
        {
            return Err(refused(
                project_id,
                "PROJECT_ROOT_MISMATCH",
                format!(
                    "project {project_id} is rooted at {}, not {path}; the project index always runs over the registered root",
                    defaults.path
                ),
            ));
        }
        // Panel overrides beyond the root are project-record edits: apply
        // them through the update call first so the index pass and the
        // record stay in agreement.
        if overrides.extensions.is_some()
            || overrides.exclude_dirs.is_some()
            || overrides.respect_gitignore.is_some()
            || overrides.ignore_patterns.is_some()
        {
            client
                .update_project(
                    project_id,
                    &UpdateProjectRequest {
                        extensions: overrides.extensions.clone(),
                        exclude_dirs: overrides.exclude_dirs.clone(),
                        respect_gitignore: overrides.respect_gitignore,
                        ignore_patterns: overrides.ignore_patterns.clone(),
                        ..UpdateProjectRequest::default()
                    },
                )
                .await?;
        }
        client.index_project(project_id).await
    })
}

fn record_matches(project: &ProjectConfig, project_id: i64) -> bool {
    project.project_id == project_id
}

fn refused(project_id: i64, code: &str, message: String) -> ClientError {
    ClientError::Rejected(Box::new(cce_client::RejectedFailure {
        method: cce_client::ApiMethod::Post,
        path: format!("/api/project/{project_id}/index"),
        status: 400,
        code: Some(code.to_string()),
        message,
        details: None,
        field: None,
        hint: None,
    }))
}

pub fn incremental(
    cx: &App,
    client: Client,
    project_id: i64,
    add: Vec<String>,
    remove: Vec<String>,
    force: bool,
) -> Task<Result<IncrementalIndexResponse, ClientError>> {
    runtime::spawn(cx, async move {
        let request = IncrementalIndexRequest {
            files_to_index: add,
            files_to_remove: remove,
            force_reindex: force,
        };
        client.incremental_index(project_id, &request).await
    })
}

pub fn parse(
    cx: &App,
    client: Client,
    file_path: String,
) -> Task<Result<ParseResponse, ClientError>> {
    runtime::spawn(cx, async move {
        client.parse_file(&ParseRequest { file_path }).await
    })
}

pub fn summary(
    cx: &App,
    client: Client,
    files: Vec<String>,
    directories: Vec<String>,
    recursive: bool,
) -> Task<Result<SummaryResponse, ClientError>> {
    let request = summary_request(files, directories, recursive);
    runtime::spawn(cx, async move { client.summary(&request).await })
}

/// Summary request for the panel's two path fields.
///
/// The file cap mirrors the contract default: asking for more would only make
/// the server truncate, so the panel does not offer it.
fn summary_request(
    files: Vec<String>,
    directories: Vec<String>,
    recursive: bool,
) -> SummaryRequest {
    SummaryRequest {
        file_paths: files,
        directory_paths: directories,
        extensions: Vec::new(),
        exclude_dirs: Vec::new(),
        respect_gitignore: true,
        ignore_patterns: Vec::new(),
        recursive,
        max_files: 100,
    }
}

pub fn stats(
    cx: &App,
    client: Client,
    project_id: i64,
) -> Task<Result<IndexStatsResponse, ClientError>> {
    runtime::spawn(cx, async move { client.index_stats(project_id).await })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record() -> ProjectConfig {
        ProjectConfig {
            project_id: 7,
            name: "core".to_string(),
            root_path: " /src/core ".to_string(),
            extensions: vec!["rs".to_string()],
            exclude_dirs: vec!["target".to_string()],
            respect_gitignore: true,
            ignore_patterns: vec!["*.snap".to_string()],
            created_at: "2026-01-01T00:00:00Z".to_string(),
            last_indexed: None,
        }
    }

    #[test]
    fn defaults_come_from_the_record() {
        let defaults = IndexDefaults::from_record(&record()).expect("root present");
        assert_eq!(defaults.path, "/src/core");
        assert_eq!(defaults.extensions, vec!["rs".to_string()]);
        assert_eq!(defaults.exclude_dirs, vec!["target".to_string()]);
        assert_eq!(defaults.ignore_patterns, vec!["*.snap".to_string()]);
        assert!(defaults.respect_gitignore);
    }

    #[test]
    fn a_record_without_a_root_cannot_be_indexed() {
        let mut project = record();
        project.root_path = "   ".to_string();
        assert!(IndexDefaults::from_record(&project).is_none());
    }

    #[test]
    fn only_the_matching_record_is_used() {
        let project = record();
        assert!(record_matches(&project, 7));
        assert!(!record_matches(&project, 8));
    }

    #[test]
    fn summary_request_keeps_both_path_fields() {
        let request = summary_request(
            vec!["src/main.rs".to_string()],
            vec!["src/parser".to_string()],
            false,
        );
        assert_eq!(request.file_paths, vec!["src/main.rs".to_string()]);
        assert_eq!(request.directory_paths, vec!["src/parser".to_string()]);
        assert!(!request.recursive);
        assert_eq!(request.max_files, 100);
        assert!(request.respect_gitignore);
    }
}
