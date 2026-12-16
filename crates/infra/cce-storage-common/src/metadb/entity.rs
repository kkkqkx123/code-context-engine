//! Core file and entity record types.

use serde::{Deserialize, Serialize};

pub type DbId = i64;

/// Visible content hash of one file in the active generation view.
///
/// Rows whose stored hash is `None` are still visible paths (they count
/// for change detection) but carry no hash for comparison.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileHashEntry {
    pub path: String,
    pub content_hash: Option<String>,
}

/// Selector narrowing a file listing to exact paths and/or one module.
///
/// `module_prefix` matches the first path segment exactly, so `src`
/// selects `src` itself and everything under `src/` but not `src2/`.
/// The pseudo-module `root` selects paths without any separator.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileSelector {
    pub paths: Option<Vec<String>>,
    pub module_prefix: Option<String>,
}

impl FileSelector {
    /// Build a selector, treating empty inputs as absent.
    pub fn new(paths: Option<Vec<String>>, module_prefix: Option<String>) -> Self {
        Self {
            paths: paths.filter(|paths| !paths.is_empty()),
            module_prefix: module_prefix.filter(|prefix| !prefix.is_empty()),
        }
    }

    /// Whether `path` survives both selector dimensions.
    pub fn matches(&self, path: &str) -> bool {
        if let Some(wanted) = self.paths.as_ref()
            && !wanted.iter().any(|candidate| candidate == path)
        {
            return false;
        }
        if let Some(prefix) = self.module_prefix.as_ref() {
            if prefix == "root" {
                if path.contains('/') {
                    return false;
                }
            } else if path != prefix && !path.starts_with(&format!("{prefix}/")) {
                return false;
            }
        }
        true
    }
}

/// Lightweight file row: identity, language and content hash only.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileLightRow {
    pub path: String,
    pub language: String,
    pub content_hash: Option<String>,
}

/// File classification row: path identity with its batch and content hash.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileEpochEntry {
    pub path: String,
    pub batch_id: i64,
    pub content_hash: Option<String>,
}

/// File row ensured by an indexing batch without touching content hashes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileEnsureEntry {
    pub path: String,
    pub language: String,
    pub category: u8,
    pub last_modified: i64,
}

/// One file's entity replacement payload for a batch transaction.
///
/// Parent references use indexes into `entities` of the same file; storage
/// resolves them to the database ids returned by the insert. Records carry
/// no file id because the storage backend resolves it inside the transaction.
#[derive(Debug, Clone)]
pub struct EntityFileWrite {
    pub file: FileEnsureEntry,
    pub entities: Vec<EntityRecord>,
    pub parent_indices: Vec<Option<usize>>,
}

/// Entity row together with its owning file path.
///
/// Backs vector-side detail mapping and symbol-tool resolution without
/// exposing a join over two roundtrips.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntityWithFile {
    pub entity: EntityRecord,
    pub file_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileRecord {
    pub id: i64,
    pub path: String,
    pub language: String,
    pub category: u8,
    pub last_modified: i64,
    pub created_at: i64,
    pub project_id: i64,
    pub content_hash: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntityRecord {
    pub id: i64,
    pub name: String,
    pub kind: String,
    pub file_id: i64,
    pub signature: Option<String>,
    pub span_start_row: Option<i64>,
    pub span_end_row: Option<i64>,
    pub span_start_column: Option<i64>,
    pub span_end_column: Option<i64>,
    pub span_start_byte: Option<i64>,
    pub span_end_byte: Option<i64>,
    pub scoped_name: Option<String>,
    /// Overload discriminator aligning the data-side natural key with the
    /// relation-side `(scoped_name, kind, overload_discriminator)` identity.
    /// Empty when the entity has no overload siblings.
    #[serde(default)]
    pub overload_discriminator: String,
    pub depth: Option<i64>,
    pub parent_id: Option<i64>,
    pub metadata: Option<String>,
    pub parameters_json: Option<String>,
    pub return_type: Option<String>,
    pub doc_comment: Option<String>,
    pub modifiers_json: Option<String>,
    pub project_id: i64,
    pub epoch: i64,
    pub batch_id: i64,
    pub rank: f32,
}
