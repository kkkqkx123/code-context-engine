//! Change detection for hot update
//!
//! This module provides file change detection functionality using SQLite-based hash comparison.
//!
//! # Design Philosophy
//!
//! - Single source of truth: SQLite is the only source for file hashes
//! - No memory cache: Always read from SQLite to ensure consistency
//! - Simple and reliable: Eliminates cache synchronization issues

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;

use cce_scanner::{FSScanner, FileEntry, ScanOptions};
use cce_storage_common::MetadataStorage;
use cce_storage_common::metadb::FileHashEntry;

use crate::index::vector_store::MetadataStore;

use super::error::HotUpdateError;
use super::exclude_rules::ExcludeRules;

/// Every N scans a full re-hash is forced to bound the staleness window of
/// the mtime-based incremental scan (a file modified twice within the mtime
/// granularity with the same size would otherwise be invisible to reuse).
const FULL_SCAN_INTERVAL: u32 = 10;

/// In-memory state backing the incremental scan.
#[derive(Debug)]
struct ScanReuseState {
    /// Entries of the previous scan, keyed by relative path.
    previous_entries: HashMap<PathBuf, FileEntry>,
    /// Scans performed since the last full (non-reusing) scan.
    scans_since_full: u32,
}

/// Result of cache update operation
#[derive(Debug, Clone, Default)]
pub struct CacheUpdateResult {
    /// Newly added files
    pub added: Vec<PathBuf>,
    /// Modified files
    pub modified: Vec<PathBuf>,
    /// Unchanged files
    pub unchanged: Vec<PathBuf>,
    /// Removed files (in database but not on disk)
    pub removed: Vec<PathBuf>,
    /// Files that failed to process
    pub failed: Vec<(PathBuf, String)>,
}

impl CacheUpdateResult {
    /// Get total changed files (added + modified + removed)
    pub fn total_changes(&self) -> usize {
        self.added.len() + self.modified.len() + self.removed.len()
    }

    /// Check if there are any changes
    pub fn has_changes(&self) -> bool {
        self.total_changes() > 0
    }

    /// Get all affected paths (added + modified + removed)
    pub fn all_affected_paths(&self) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        paths.extend(self.added.clone());
        paths.extend(self.modified.clone());
        paths.extend(self.removed.clone());
        paths
    }
}

/// File change detector
///
/// Detects file changes by comparing current filesystem state with the
/// hashes stored in the relation backend, the single source of truth.
#[derive(Debug)]
pub struct ChangeDetector {
    /// Relation backend holding the content hashes
    store: MetadataStore,
    /// Scan options for file discovery
    scan_options: ScanOptions,
    /// Exclude rules for filtering files
    exclude_rules: Option<ExcludeRules>,
    /// Project ID for scoped queries (must be set via set_project_id before use)
    project_id: i64,
    /// Incremental-scan reuse state (previous entries + full-scan cadence).
    scan_reuse: Mutex<ScanReuseState>,
}

impl ChangeDetector {
    /// Create a new change detector
    pub fn new(store: MetadataStore, scan_options: ScanOptions) -> Self {
        Self {
            store,
            scan_options,
            exclude_rules: None,
            project_id: 0,
            scan_reuse: Mutex::new(ScanReuseState {
                previous_entries: HashMap::new(),
                scans_since_full: 0,
            }),
        }
    }

    /// Set the project ID for scoped file change detection
    pub fn set_project_id(&mut self, project_id: i64) {
        self.project_id = project_id;
    }

    /// Update the root path for scanning
    ///
    /// This should be called when initializing with a specific project root.
    pub fn set_root_path(&mut self, root_path: &str) {
        self.scan_options.root_path = root_path.to_string();
    }

    /// Visible `(path, content_hash)` pairs of the active generation view.
    ///
    /// Own-generation rows win over inherited ones; overrides hide inherited
    /// rows but never rows the published generation owns itself.
    async fn visible_hashes(&self) -> Result<Vec<FileHashEntry>, HotUpdateError> {
        Ok(self.store.files_visible_hashes(self.project_id).await?)
    }

    /// Epoch baseline hashes are recorded against: the active generation's
    /// own epoch, falling back to 0 for a project that was never published.
    pub(crate) async fn write_epoch(&self) -> Result<i64, HotUpdateError> {
        if let Some(manifest) = self.store.manifest_active(self.project_id).await? {
            return Ok(manifest.data_epoch);
        }
        Ok(self
            .store
            .project_meta_get_int_optional(self.project_id, "active_epoch")
            .await?
            .unwrap_or(0))
    }

    /// Record `(path, content_hash)` pairs at an epoch.
    async fn record_hashes(
        &self,
        epoch: i64,
        hashes: &[(PathBuf, String)],
    ) -> Result<(), HotUpdateError> {
        if hashes.is_empty() {
            return Ok(());
        }
        let entries: Vec<(String, String)> = hashes
            .iter()
            .map(|(path, hash)| (path.to_string_lossy().into_owned(), hash.clone()))
            .collect();
        self.store
            .files_record_hashes(self.project_id, epoch, &entries)
            .await?;
        Ok(())
    }

    /// Update scan options (for config reload)
    pub fn set_scan_options(&mut self, scan_options: ScanOptions) {
        self.scan_options = scan_options;
        // New roots/patterns invalidate the previous scan's fingerprints.
        self.scan_reuse
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .previous_entries
            .clear();
        self.scan_reuse
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .scans_since_full = 0;
    }

    /// Get scan options
    pub fn scan_options(&self) -> &ScanOptions {
        &self.scan_options
    }

    /// Scan the project, reusing the previous scan's content hashes for
    /// files whose (size, mtime) fingerprint is unchanged.
    ///
    /// Every `FULL_SCAN_INTERVAL` scans a full re-hash is forced to bound the
    /// mtime-granularity staleness window (a file modified twice within the
    /// mtime granularity with the same size would otherwise be invisible).
    async fn scan_entries(&self) -> Result<Vec<FileEntry>, HotUpdateError> {
        let (reuse_previous, force_full) = {
            let state = self
                .scan_reuse
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let force_full = state.scans_since_full >= FULL_SCAN_INTERVAL;
            let reuse_previous = if force_full {
                HashMap::new()
            } else {
                state.previous_entries.clone()
            };
            (reuse_previous, force_full)
        };

        let mut scanner = FSScanner::new();
        let entries = if reuse_previous.is_empty() {
            scanner
                .scan(&self.scan_options)
                .map_err(|e| HotUpdateError::scan(e.to_string()))?
        } else {
            scanner
                .scan_incremental(&self.scan_options, &reuse_previous)
                .map_err(|e| HotUpdateError::scan(e.to_string()))?
        };

        let mut state = self
            .scan_reuse
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.previous_entries = entries
            .iter()
            .map(|entry| (entry.relative_path.clone(), entry.clone()))
            .collect();
        state.scans_since_full = if force_full {
            0
        } else {
            state.scans_since_full.saturating_add(1)
        };
        drop(state);

        Ok(entries)
    }

    /// Check if there are file changes (without updating)
    ///
    /// Performs a quick scan to detect if any files have changed or been deleted.
    ///
    /// An unreadable state is reported as "changed" rather than "unchanged":
    /// unknown is not no-change, and the caller then runs the authoritative
    /// [`Self::scan_and_detect`] whose failure surfaces instead of leaving
    /// the index silently stale.
    pub async fn check_changes(&self) -> bool {
        match self.scan_and_check().await {
            Ok(has_changes) => has_changes,
            Err(error) => {
                tracing::error!(%error, "Failed to check for file changes");
                true
            }
        }
    }

    /// Resolve the change question against the cache, propagating storage
    /// failures to [`Self::check_changes`].
    async fn scan_and_check(&self) -> Result<bool, HotUpdateError> {
        let entries = self.scan_entries().await?;
        // Own-generation rows win over inherited ones; an override only
        // ever drops an inherited entry, never a row the published
        // generation owns itself.
        let visible = self.visible_hashes().await?;
        let mut stored: HashMap<PathBuf, String> = HashMap::with_capacity(visible.len());
        let mut visible_paths: HashSet<PathBuf> = HashSet::with_capacity(visible.len());
        for entry in visible {
            let path = PathBuf::from(entry.path);
            visible_paths.insert(path.clone());
            if let Some(hash) = entry.content_hash {
                stored.insert(path, hash);
            }
        }

        let mut disk_count = 0usize;
        let mut current_paths = HashSet::with_capacity(entries.len());
        // Entries without a content hash are invisible to the per-file
        // comparison below, so a deletion could hide behind balanced
        // counts when an unhashable file appears in the same scan.
        let mut saw_unhashable = false;
        for entry in &entries {
            if let Some(rules) = &self.exclude_rules
                && rules.should_exclude(entry)
            {
                continue;
            }
            disk_count += 1;
            current_paths.insert(entry.relative_path.clone());

            match &entry.content_hash {
                Some(hash) => {
                    if stored.get(&entry.relative_path) != Some(hash) {
                        return Ok(true);
                    }
                }
                None => saw_unhashable = true,
            }
        }

        // Equal counts with every disk file hashed and matched imply the
        // path sets coincide. Any other combination (count mismatch, or an
        // unhashable file that can mask a balanced add+delete batch) is
        // settled by the exact set difference used by scan_and_detect.
        if visible_paths.len() == disk_count && !saw_unhashable {
            return Ok(false);
        }
        Ok(visible_paths
            .into_iter()
            .any(|path| !current_paths.contains(&path)))
    }

    /// Scan files and detect changes
    ///
    /// Returns detailed information about added, modified, removed, and unchanged files.
    pub async fn scan_and_detect(&self) -> Result<CacheUpdateResult, HotUpdateError> {
        let entries = self.scan_entries().await?;

        let mut result = CacheUpdateResult::default();

        // Filter entries using exclude rules
        let filtered_entries: Vec<_> = entries
            .iter()
            .filter(|entry| {
                if let Some(rules) = &self.exclude_rules {
                    !rules.should_exclude(entry)
                } else {
                    true // No rules, include all
                }
            })
            .cloned()
            .collect();

        let current_paths: HashSet<PathBuf> = filtered_entries
            .iter()
            .map(|e| e.relative_path.clone())
            .collect();

        // Find removed files (in the generation view but not on disk)
        for path in self.find_removed_files(&current_paths).await? {
            result.removed.push(path);
        }

        // Load every visible (path, hash) pair of the active generation view
        // in one pass so the per-file comparison below touches the backend
        // once per round (and resolves the epoch view once) instead of once
        // per file.
        let stored_hashes = self.load_stored_hashes().await?;

        // Check for added/modified files
        for entry in &filtered_entries {
            if let Some(new_hash) = &entry.content_hash {
                match stored_hashes.get(&entry.relative_path) {
                    None => {
                        // New file
                        result.added.push(entry.relative_path.clone());
                    }
                    Some(old) if old != new_hash => {
                        // Modified file
                        result.modified.push(entry.relative_path.clone());
                    }
                    _ => {
                        // Unchanged
                        result.unchanged.push(entry.relative_path.clone());
                    }
                }
            }
        }

        Ok(result)
    }

    /// Initialize detector by scanning files and storing their hashes in SQLite.
    ///
    /// Should be called during initialization to establish the baseline.
    pub async fn initialize(&self) -> Result<usize, HotUpdateError> {
        let entries = self.scan_entries().await?;

        let filtered = entries
            .iter()
            .filter(|entry| match &self.exclude_rules {
                Some(rules) => !rules.should_exclude(entry),
                None => true,
            })
            .collect::<Vec<_>>();

        // Store every file's hash in SQLite so subsequent scan_and_detect()
        // sees them as "unchanged" rather than "added".
        let hashes = filtered
            .iter()
            .filter_map(|entry| {
                entry
                    .content_hash
                    .as_ref()
                    .map(|hash| (entry.relative_path.clone(), hash.clone()))
            })
            .collect::<Vec<_>>();

        self.store
            .ensure_project(self.project_id, &self.scan_options.root_path)
            .await?;
        self.record_hashes(self.write_epoch().await?, &hashes)
            .await?;

        tracing::info!(count = filtered.len(), "Change detector initialized");

        Ok(filtered.len())
    }

    /// Update file cache with new hashes after processing
    ///
    /// This method should be called after files are successfully processed
    /// to update their hashes in the database. This prevents the same files
    /// from being re-processed in subsequent scans.
    ///
    /// # Arguments
    ///
    /// * `entries` - FileEntry items with content hashes to update in the database
    pub async fn update_cache_with_hashes(
        &self,
        entries: &[cce_scanner::FileEntry],
    ) -> Result<(), HotUpdateError> {
        let hashes = entries
            .iter()
            .filter_map(|entry| {
                entry
                    .content_hash
                    .as_ref()
                    .map(|hash| (entry.relative_path.clone(), hash.clone()))
            })
            .collect::<Vec<_>>();
        if hashes.is_empty() {
            return Ok(());
        }

        // Baseline hashes are recorded against the active generation's own
        // epoch: unchanged files keep resolving through the inheritance chain.
        self.record_hashes(self.write_epoch().await?, &hashes)
            .await?;

        tracing::trace!(count = hashes.len(), "Updated file hashes in cache");
        Ok(())
    }

    /// Load every visible `(path, content_hash)` pair of the active
    /// generation view in a single pass.
    ///
    /// Used by [`Self::scan_and_detect`] so per-file comparison touches the
    /// backend once per round (and resolves the epoch view once) instead of
    /// once per file. Rows without a stored hash are skipped: a file whose
    /// stored hash is missing counts as "added".
    async fn load_stored_hashes(&self) -> Result<HashMap<PathBuf, String>, HotUpdateError> {
        let mut stored = HashMap::new();
        for entry in self.visible_hashes().await? {
            if let Some(hash) = entry.content_hash {
                stored.insert(PathBuf::from(entry.path), hash);
            }
        }
        Ok(stored)
    }

    /// Find removed files (visible in the generation view but not on disk)
    async fn find_removed_files(
        &self,
        current_paths: &HashSet<PathBuf>,
    ) -> Result<Vec<PathBuf>, HotUpdateError> {
        let mut removed = Vec::new();
        for entry in self.visible_hashes().await? {
            let path = PathBuf::from(entry.path);
            if !current_paths.contains(&path) {
                removed.push(path);
            }
        }
        Ok(removed)
    }

    /// Count file records visible from the active generation view.
    pub async fn count_stored_files(&self) -> Result<usize, HotUpdateError> {
        Ok(self.visible_hashes().await?.len())
    }
}

#[cfg(test)]
mod tests;
