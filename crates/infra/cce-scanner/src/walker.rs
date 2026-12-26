//! Directory walker and file system scanner
//!
//! This module provides file system scanning functionality, including:
//! - Directory traversal
//! - Symlink cycle detection
//! - Streaming scan with batch callbacks for memory efficiency
//!
//! # Architecture
//!
//! The scanner uses composition to delegate specific responsibilities:
//! - `PatternMatcher`: Handles include/exclude/gitignore pattern matching
//! - `FileProcessor`: Handles file content reading, hashing, and language detection
//! - `PathTracker`: Handles symlink cycle detection
//!
//! # Streaming vs Buffered Scanning
//!
//! Two scanning modes are provided:
//!
//! 1. **Buffered** (`scan`): Returns all entries at once. Simple but uses more memory.
//! 2. **Streaming** (`scan_streaming`): Calls callback for each batch. Lower memory footprint.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rayon::prelude::*;
use tracing::{debug, warn};

use crate::error::Result;
use crate::file_processor::FileProcessor;
use crate::models::FileEntry;
use crate::path_tracker::PathTracker;
use crate::pattern_matcher::{PatternLoadOptions, PatternMatcher};
use cce_config::ScannerConfig;
use cce_metrics::ScannerMetrics;
use cce_plugin::default_timeout_for;
use cce_types::error::common;

/// Scan options for file system scanning
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScanOptions {
    /// Root path to scan
    pub root_path: String,
    /// Include patterns (glob patterns)
    pub include_patterns: Vec<String>,
    /// Exclude patterns (glob patterns)
    pub exclude_patterns: Vec<String>,
    /// Whether to follow symbolic links
    pub follow_symlinks: bool,
    /// Whether to respect .gitignore files
    pub respect_gitignore: bool,
    /// Additional .gitignore-style patterns
    pub gitignore_patterns: Vec<String>,
    /// Path to .gitignore file (if not in root)
    pub gitignore_path: Option<PathBuf>,
    /// Maximum file size to read content (in bytes)
    pub max_content_size: Option<u64>,
    /// Maximum file size to process in bytes, files larger than this will be skipped
    pub max_file_size: Option<u64>,
    /// Upper bound on scan worker parallelism.
    ///
    /// Unset uses the global rayon pool (the machine's available parallelism),
    /// `0` or `1` disables parallel scanning, and a larger value builds a
    /// dedicated pool of that many threads.
    pub parallelism: Option<usize>,
    /// Byte budget for retaining scan-read bytes for the processing
    /// phase (see [`RetainedBytes`](crate::RetainedBytes)). Zero
    /// disables retention; the full-index path aligns it with the
    /// batch wave byte budget.
    pub retained_bytes_budget: u64,
}

impl ScanOptions {
    /// Convert to pattern load options
    fn to_pattern_load_options(&self) -> PatternLoadOptions {
        PatternLoadOptions {
            include_patterns: self.include_patterns.clone(),
            exclude_patterns: self.exclude_patterns.clone(),
            respect_gitignore: self.respect_gitignore,
            gitignore_patterns: self.gitignore_patterns.clone(),
            gitignore_path: self.gitignore_path.clone(),
        }
    }
}

impl From<ScannerConfig> for ScanOptions {
    fn from(config: ScannerConfig) -> Self {
        Self {
            root_path: String::new(), // Must be set by caller
            include_patterns: config.include_patterns,
            exclude_patterns: config.exclude_patterns,
            follow_symlinks: config.follow_symlinks,
            respect_gitignore: config.respect_gitignore,
            gitignore_patterns: config.gitignore_patterns,
            gitignore_path: None,
            max_content_size: Some(config.default_max_content_size),
            max_file_size: config.max_file_size,
            parallelism: config.parallelism,
            retained_bytes_budget: 0,
        }
    }
}

/// A path-level failure encountered while scanning: an unreadable directory,
/// an inaccessible entry, or a file that could not be processed. The scan
/// skips such paths (matching the per-file skip semantics) but records them
/// so callers can surface the loss instead of silently indexing less.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanFailure {
    pub path: PathBuf,
    pub reason: String,
}

/// Buffered scan result: the file entries plus every path that was skipped
/// with an error during the walk.
#[derive(Debug, Default)]
pub struct ScanReport {
    pub entries: Vec<FileEntry>,
    pub failures: Vec<ScanFailure>,
}

/// Streaming scan result: the file count plus every path that was skipped
/// with an error during the walk.
#[derive(Debug, Default)]
pub struct StreamingScanReport {
    pub files_scanned: usize,
    pub failures: Vec<ScanFailure>,
}

/// Filter-configuration failures that drift the scanned set.
///
/// Dropped include patterns narrow the set, dropped excludes and broken
/// ignore files widen it, and never-matching ignore entries silently keep
/// files that should be excluded. Each is recorded against the scan root
/// so the loss is visible in the report instead of warn-only.
fn pattern_config_failures(matcher: &PatternMatcher, root: &Path) -> Vec<ScanFailure> {
    let mut failures = Vec::new();
    for dropped in matcher.dropped_globs() {
        failures.push(ScanFailure {
            path: root.to_path_buf(),
            reason: format!("invalid glob pattern dropped: {dropped}"),
        });
    }
    if let Some(error) = matcher.ignore_load_error() {
        failures.push(ScanFailure {
            path: root.to_path_buf(),
            reason: error.to_string(),
        });
    }
    let invalid = matcher.invalid_gitignore_patterns();
    if invalid > 0 {
        failures.push(ScanFailure {
            path: root.to_path_buf(),
            reason: format!("{invalid} ignore patterns never match and were kept as no-ops"),
        });
    }
    failures
}

/// File system scanner implementation
///
/// Uses composition to delegate pattern matching and file processing
/// to specialized components.
pub struct FSScanner {
    /// File processor for reading and analyzing files
    file_processor: FileProcessor,
    /// Optional scanner metrics collector
    scanner_metrics: Option<Arc<ScannerMetrics>>,
    /// Plugin registry for the `FileFilter` capability.
    plugin_registry: Option<Arc<cce_plugin::PluginRegistry>>,
}

impl Default for FSScanner {
    fn default() -> Self {
        Self::new()
    }
}

impl FSScanner {
    /// Create a new file system scanner
    pub fn new() -> Self {
        Self {
            file_processor: FileProcessor::default(),
            scanner_metrics: None,
            plugin_registry: None,
        }
    }

    /// Attach scanner metrics collector
    pub fn with_scanner_metrics(mut self, metrics: Arc<ScannerMetrics>) -> Self {
        self.scanner_metrics = Some(metrics);
        self
    }

    /// Attach a plugin registry for the `FileFilter` capability.
    pub fn with_plugin_registry(mut self, registry: Arc<cce_plugin::PluginRegistry>) -> Self {
        self.plugin_registry = Some(registry);
        self
    }

    /// Enable scan-byte retention under `budget` and return the shared
    /// cache handle the processing phase consumes.
    pub fn with_retained_bytes_budget(mut self, budget: u64) -> Self {
        self.file_processor = self
            .file_processor
            .with_retained_bytes(Arc::new(crate::RetainedBytes::new(budget)));
        self
    }

    /// The scan-retained bytes cache, when retention was enabled.
    pub fn retained_bytes(&self) -> Option<Arc<crate::RetainedBytes>> {
        self.file_processor.retained_bytes_handle()
    }

    /// Get a reference to the scanner metrics, if attached
    pub fn scanner_metrics(&self) -> Option<&Arc<ScannerMetrics>> {
        self.scanner_metrics.as_ref()
    }

    /// Reset the scanner state for reuse
    pub fn reset(&mut self) {
        // FileProcessor is stateless, nothing to reset
    }

    /// Create IO error with context, preserving the original error kind
    fn io_error(context: &str, path: &Path, e: std::io::Error) -> crate::error::ScannerError {
        crate::error::ScannerError::Io(common::IoError::from(std::io::Error::new(
            e.kind(),
            format!("{}: {} - {}", context, path.display(), e),
        )))
    }

    /// Validate and prepare root path for scanning
    fn prepare_root_path(root_path: &str) -> Result<PathBuf> {
        let root = Path::new(root_path);
        let abs_root = root
            .canonicalize()
            .map_err(|e| Self::io_error("failed to canonicalize root path", root, e))?;

        if !abs_root.exists() {
            return Err(crate::error::ScannerError::NotFound(
                cce_types::error::common::NotFoundError::new(format!(
                    "directory does not exist: {}",
                    abs_root.display()
                )),
            ));
        }

        if !abs_root.is_dir() {
            return Err(crate::error::ScannerError::invalid_argument(format!(
                "path is not a directory: {}",
                abs_root.display()
            )));
        }

        Ok(abs_root)
    }

    /// Scan a directory with streaming callback for each batch
    ///
    /// This method provides memory-efficient scanning by processing files
    /// in batches and calling the callback for each batch.
    pub fn scan_streaming<F>(
        &mut self,
        opts: &ScanOptions,
        batch_size: usize,
        mut callback: F,
    ) -> Result<usize>
    where
        F: FnMut(&mut Vec<FileEntry>),
    {
        let report = self.scan_streaming_report(opts, batch_size, &mut callback)?;
        Ok(report.files_scanned)
    }

    /// Streaming scan that also reports every path skipped with an error.
    ///
    /// The callback shape is unchanged; failures are collected during the
    /// walk and returned in the report so streaming callers get the same
    /// loss visibility as [`Self::scan_report`].
    pub fn scan_streaming_report<F>(
        &mut self,
        opts: &ScanOptions,
        batch_size: usize,
        mut callback: F,
    ) -> Result<StreamingScanReport>
    where
        F: FnMut(&mut Vec<FileEntry>),
    {
        let abs_root = Self::prepare_root_path(&opts.root_path)?;

        debug!(
            root_path = %abs_root.display(),
            batch_size = batch_size,
            follow_symlinks = opts.follow_symlinks,
            respect_gitignore = opts.respect_gitignore,
            max_file_size = ?opts.max_file_size,
            "Starting streaming file system scan"
        );

        let pattern_matcher =
            PatternMatcher::from_options(&opts.to_pattern_load_options(), &abs_root);
        let mut walker = DirectoryWalker::new(
            &self.file_processor,
            opts,
            &abs_root,
            &pattern_matcher,
            self.scanner_metrics.clone(),
        )
        .with_plugin_registry(self.plugin_registry.clone());

        let mut batch = Vec::with_capacity(batch_size);
        let mut total_count = 0;
        let mut batch_num = 0;

        let result = walker.walk(&mut |file_entry| {
            batch.push(file_entry);
            total_count += 1;

            if batch.len() >= batch_size {
                batch_num += 1;
                callback(&mut batch);
                batch.clear();
            }
            Ok(())
        });

        // Process final batch if not empty
        if !batch.is_empty() {
            batch_num += 1;
            debug!(
                batch_num = batch_num,
                files_in_batch = batch.len(),
                "Processing final batch"
            );
            callback(&mut batch);
        }

        let dirs_count = walker.dirs_count();
        let mut failures = walker.into_failures();
        failures.extend(pattern_config_failures(&pattern_matcher, &abs_root));

        result?;

        debug!(
            total_files = total_count,
            directories_scanned = dirs_count,
            batches_processed = batch_num,
            scan_failures = failures.len(),
            "Streaming scan completed successfully"
        );
        Ok(StreamingScanReport {
            files_scanned: total_count,
            failures,
        })
    }

    /// Scan a directory and return all file entries
    ///
    /// This is a convenience method that internally uses streaming scan
    /// and collects all entries. Prefer [`Self::scan_report`] to also observe
    /// the paths that were skipped with errors.
    pub fn scan(&mut self, opts: &ScanOptions) -> Result<Vec<FileEntry>> {
        Ok(self.scan_report(opts)?.entries)
    }

    /// Scan a directory and report both the file entries and every path that
    /// was skipped with an error (unreadable directories, inaccessible
    /// entries, files that failed to process).
    pub fn scan_report(&mut self, opts: &ScanOptions) -> Result<ScanReport> {
        self.scan_impl(opts, None)
    }

    /// Incremental scan: reuse the content hashes of `previous` (keyed by
    /// relative path) for files whose (size, mtime) fingerprint is unchanged,
    /// so unchanged files are never re-read or re-hashed.
    ///
    /// # Correctness note
    ///
    /// Reuse relies on mtime granularity. Callers that need to bound the
    /// staleness window (files modified twice within the mtime granularity
    /// with the same size) must periodically force a full scan instead.
    pub fn scan_incremental(
        &mut self,
        opts: &ScanOptions,
        previous: &HashMap<PathBuf, FileEntry>,
    ) -> Result<Vec<FileEntry>> {
        Ok(self.scan_incremental_report(opts, previous)?.entries)
    }

    /// Incremental scan returning both entries and skipped-path failures.
    pub fn scan_incremental_report(
        &mut self,
        opts: &ScanOptions,
        previous: &HashMap<PathBuf, FileEntry>,
    ) -> Result<ScanReport> {
        self.scan_impl(opts, Some(previous))
    }

    fn scan_impl(
        &mut self,
        opts: &ScanOptions,
        previous_entries: Option<&HashMap<PathBuf, FileEntry>>,
    ) -> Result<ScanReport> {
        let abs_root = Self::prepare_root_path(&opts.root_path)?;

        debug!(
            root_path = %abs_root.display(),
            follow_symlinks = opts.follow_symlinks,
            respect_gitignore = opts.respect_gitignore,
            reuse_previous = previous_entries.is_some(),
            "Starting buffered file system scan"
        );

        let pattern_matcher =
            PatternMatcher::from_options(&opts.to_pattern_load_options(), &abs_root);
        let mut walker = DirectoryWalker::new(
            &self.file_processor,
            opts,
            &abs_root,
            &pattern_matcher,
            self.scanner_metrics.clone(),
        )
        .with_plugin_registry(self.plugin_registry.clone())
        .with_previous_entries(previous_entries);

        let mut entries = Vec::new();
        let result = walker.walk(&mut |file_entry| {
            entries.push(file_entry);
            Ok(())
        });

        let dirs_count = walker.dirs_count();
        let mut failures = walker.into_failures();
        failures.extend(pattern_config_failures(&pattern_matcher, &abs_root));

        result?;

        debug!(
            directory = %abs_root.display(),
            files_found = entries.len(),
            directories_scanned = dirs_count,
            scan_failures = failures.len(),
            "Buffered scan completed"
        );

        Ok(ScanReport { entries, failures })
    }
}

/// Outcome of processing one regular file during the walk.
///
/// The parallel file pass classifies each file into exactly one outcome so
/// the caller can preserve ordering (callback for entries, failure collection
/// for skips) after the batch completes.
enum FileOutcome {
    /// File was accepted; emit it through the scan callback.
    Entry(FileEntry),
    /// File was filtered out (built-in or plugin) and produces no entry.
    Skipped,
    /// File could not be processed and was skipped with an error.
    Failure(ScanFailure),
}

/// Internal directory walker
///
/// Handles the recursive directory traversal with symlink cycle detection.
struct DirectoryWalker<'a> {
    file_processor: &'a FileProcessor,
    opts: &'a ScanOptions,
    root_path: &'a Path,
    pattern_matcher: &'a PatternMatcher,
    path_tracker: PathTracker,
    dirs_count: usize,
    scanner_metrics: Option<Arc<ScannerMetrics>>,
    /// Plugin registry for the `FileFilter` capability.
    plugin_registry: Option<Arc<cce_plugin::PluginRegistry>>,
    /// Per-directory `FileFilter` decisions (`true` = force-include,
    /// `false` = force-exclude). Only non-`Neutral` directory decisions are
    /// cached and reused for the whole subtree, avoiding a plugin call for
    /// every file under a decided directory.
    ///
    /// Interior-mutable so the parallel file pass can consult the cache while
    /// directory decisions are inserted by the sequential directory walk.
    filter_cache: Mutex<HashMap<PathBuf, bool>>,
    /// Entries of the previous scan keyed by relative path. Files whose
    /// (size, mtime) fingerprint is unchanged reuse the previous content hash
    /// instead of re-reading and re-hashing the file (incremental scan).
    previous_entries: Option<&'a HashMap<PathBuf, FileEntry>>,
    /// Paths skipped with an error during the walk (permission failures,
    /// unreadable directories, files that failed to process). Surfaced in
    /// `ScanReport` so silent subtree loss becomes visible to callers.
    failures: Vec<ScanFailure>,
    /// Dedicated thread pool for bounded scan parallelism, built on first use
    /// when `ScanOptions::parallelism` asks for more than one thread. Kept
    /// `None` (global pool) otherwise.
    pool: Option<rayon::ThreadPool>,
}

impl<'a> DirectoryWalker<'a> {
    fn new(
        file_processor: &'a FileProcessor,
        opts: &'a ScanOptions,
        root_path: &'a Path,
        pattern_matcher: &'a PatternMatcher,
        scanner_metrics: Option<Arc<ScannerMetrics>>,
    ) -> Self {
        Self {
            file_processor,
            opts,
            root_path,
            pattern_matcher,
            path_tracker: PathTracker::new(),
            dirs_count: 0,
            scanner_metrics,
            plugin_registry: None,
            filter_cache: Mutex::new(HashMap::new()),
            previous_entries: None,
            failures: Vec::new(),
            pool: None,
        }
    }

    /// Take the collected scan failures out of the walker.
    fn into_failures(self) -> Vec<ScanFailure> {
        self.failures
    }

    /// Record a path that was skipped with an error, keeping the walk alive.
    fn record_failure(&mut self, path: &Path, reason: impl Into<String>) {
        self.record_failure_owned(ScanFailure {
            path: path.to_path_buf(),
            reason: reason.into(),
        });
    }

    /// Record an already-built failure, keeping the walk alive.
    fn record_failure_owned(&mut self, failure: ScanFailure) {
        if let Some(metrics) = &self.scanner_metrics {
            metrics.record_scan_error();
        }
        self.failures.push(failure);
    }

    /// Attach a plugin registry for the `FileFilter` capability.
    fn with_plugin_registry(
        mut self,
        plugin_registry: Option<Arc<cce_plugin::PluginRegistry>>,
    ) -> Self {
        self.plugin_registry = plugin_registry;
        self
    }

    /// Attach the previous scan's entries (keyed by relative path) so files
    /// with an unchanged (size, mtime) fingerprint skip re-hashing.
    fn with_previous_entries(
        mut self,
        previous_entries: Option<&'a HashMap<PathBuf, FileEntry>>,
    ) -> Self {
        self.previous_entries = previous_entries;
        self
    }

    /// Root-relative view of `path`, used for pattern matching so that
    /// patterns like `tests/**` match regardless of the absolute root.
    fn pattern_path<'b>(&self, path: &'b Path) -> &'b Path {
        path.strip_prefix(self.root_path).unwrap_or(path)
    }

    /// Look up the nearest cached directory-prefix decision for `path`.
    ///
    /// The cache holds non-`Neutral` directory decisions; a file or nested
    /// directory inherits the decision of its nearest decided ancestor.
    fn cached_filter_decision(&self, path: &Path) -> Option<bool> {
        let cache = self
            .filter_cache
            .lock()
            .expect("scanner filter cache poisoned");
        let mut current = Some(path);
        while let Some(dir) = current {
            if let Some(decision) = cache.get(dir) {
                return Some(*decision);
            }
            current = dir.parent();
        }
        None
    }

    /// Ask `FileFilter` plugins for an inclusion/exclusion decision.
    ///
    /// Only the override tier (priority ≥ 0) is consulted here: the first
    /// non-`Neutral` decision wins; all-neutral defers to the built-in
    /// `PatternMatcher` (handled by the caller), after which the
    /// below-builtin fallback tier (negative priority) may veto via
    /// [`Self::plugin_filter_fallback_decision`]. Directory decisions are
    /// cached per directory prefix and reused for the whole subtree, so
    /// descendant files/dirs skip the plugin call entirely.
    fn plugin_filter_decision(&self, path: &Path, is_directory: bool, size: u64) -> Option<bool> {
        let registry = self.plugin_registry.clone()?;

        if let Some(decision) = self.cached_filter_decision(path) {
            return Some(decision);
        }

        let path_lossy = path.to_string_lossy().to_string();
        let (above, _) = registry.get_override_plugins(
            cce_plugin::PluginCapability::FileFilter,
            Some(&path_lossy),
            None,
        );
        if above.is_empty() {
            return None;
        }

        let mut decision: Option<bool> = None;
        for plugin in above {
            let plugin_id = plugin.metadata().id.clone();
            let plugin = plugin.clone();
            let path_str = path.to_string_lossy().to_string();
            let result = cce_plugin::execute_with_timeout_blocking(
                move |_| plugin.filter_file(&path_str, is_directory, size),
                default_timeout_for("filter_file"),
                &plugin_id,
                "filter_file",
            );
            match result {
                Ok(Some(cce_types::FileFilterDecision::Include)) => {
                    decision = Some(true);
                    break;
                }
                Ok(Some(cce_types::FileFilterDecision::Exclude)) => {
                    decision = Some(false);
                    break;
                }
                Ok(Some(cce_types::FileFilterDecision::Neutral)) | Ok(None) => {}
                Err(e) => {
                    // A failing plugin never blocks the scan: the built-in
                    // matcher below always produces a decision, so the walk
                    // stays complete. The failure stays warn-only on purpose:
                    // recording it as a scan failure would mark the whole
                    // run incomplete even though filtering fell back cleanly.
                    tracing::warn!(
                        plugin = %plugin_id,
                        path = %path.display(),
                        error = %e,
                        "filter_file failed, deferring to built-in matcher"
                    );
                }
            }
        }

        if is_directory && let Some(d) = decision {
            self.filter_cache
                .lock()
                .expect("scanner filter cache poisoned")
                .insert(path.to_path_buf(), d);
        }
        decision
    }

    /// Ask below-builtin fallback `FileFilter` plugins (negative priority)
    /// after the built-in matcher already decided to include the path.
    ///
    /// The built-in matcher always produces a decision, so the fallback tier
    /// can only *veto*: an `Exclude` wins, `Include`/`Neutral` leave the
    /// built-in decision untouched. Returns `Some(false)` on a veto, `None`
    /// otherwise.
    fn plugin_filter_fallback_decision(
        &self,
        path: &Path,
        is_directory: bool,
        size: u64,
    ) -> Option<bool> {
        let registry = self.plugin_registry.clone()?;
        let path_lossy = path.to_string_lossy().to_string();
        let (_, below) = registry.get_override_plugins(
            cce_plugin::PluginCapability::FileFilter,
            Some(&path_lossy),
            None,
        );
        if below.is_empty() {
            return None;
        }
        let mut plugin_failed = false;
        for plugin in below {
            let plugin_id = plugin.metadata().id.clone();
            let plugin = plugin.clone();
            let path_str = path.to_string_lossy().to_string();
            let result = cce_plugin::execute_with_timeout_blocking(
                move |_| plugin.filter_file(&path_str, is_directory, size),
                default_timeout_for("filter_file"),
                &plugin_id,
                "filter_file",
            );
            match result {
                Ok(Some(cce_types::FileFilterDecision::Exclude)) => {
                    return Some(false);
                }
                Ok(Some(cce_types::FileFilterDecision::Include))
                | Ok(Some(cce_types::FileFilterDecision::Neutral))
                | Ok(None) => {}
                Err(e) => {
                    // Same warn-only rationale as the override tier: the
                    // built-in inclusion stands, so the walk stays complete.
                    plugin_failed = true;
                    tracing::warn!(
                        plugin = %plugin_id,
                        path = %path.display(),
                        error = %e,
                        "fallback filter_file failed, keeping built-in decision"
                    );
                }
            }
        }
        if plugin_failed {
            tracing::debug!(
                path = %path.display(),
                "fallback FileFilter tier partially failed; built-in decision kept"
            );
        }
        None
    }

    /// Get the count of directories scanned
    fn dirs_count(&self) -> usize {
        self.dirs_count
    }

    /// Walk the directory tree and call callback for each file
    fn walk<F>(&mut self, callback: &mut F) -> Result<()>
    where
        F: FnMut(FileEntry) -> Result<()>,
    {
        self.walk_dir(self.root_path, callback)
    }

    fn walk_dir<F>(&mut self, dir: &Path, callback: &mut F) -> Result<()>
    where
        F: FnMut(FileEntry) -> Result<()>,
    {
        // Symlink cycle detection
        if self.path_tracker.is_visited(dir) {
            warn!(path = %dir.display(), "Detected symlink cycle, skipping");
            self.record_failure(dir, "skipped symlink cycle to prevent infinite traversal");
            return Ok(());
        }
        self.path_tracker.mark_visited(dir.to_path_buf());
        self.dirs_count += 1;

        // An unreadable directory (permissions, races with removal) must not
        // abort the whole scan; the per-file error path already skips instead.
        let entries_iter = match std::fs::read_dir(dir) {
            Ok(iter) => iter,
            Err(e) => {
                warn!(path = %dir.display(), error = %e, "Failed to read directory, skipping");
                self.record_failure(dir, format!("failed to read directory: {e}"));
                return Ok(());
            }
        };

        // Regular files are collected into runs and processed in parallel;
        // a directory or symlink flushes the run first so the emitted entry
        // order matches a sequential depth-first walk.
        let mut file_batch: Vec<PathBuf> = Vec::new();

        for entry in entries_iter {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    warn!(path = %dir.display(), error = %e, "Failed to access directory entry, skipping");
                    self.record_failure(dir, format!("failed to access directory entry: {e}"));
                    continue;
                }
            };

            let path = entry.path();

            // Non-UTF-8 paths cannot be persisted losslessly as storage keys
            // (SQLite `UNIQUE(project_id, epoch, path)`, Qdrant point IDs,
            // BM25 document IDs); skip them at the scan boundary instead of
            // silently mangling them via `to_string_lossy`.
            if cce_types::path::is_non_utf8(&path) {
                warn!(
                    path = %path.to_string_lossy(),
                    "Skipping path with non-UTF-8 components (cannot be indexed losslessly)"
                );
                self.record_failure(
                    &path,
                    "skipped non-UTF-8 path that cannot be indexed losslessly",
                );
                continue;
            }

            let file_type = match entry.file_type() {
                Ok(file_type) => file_type,
                Err(e) => {
                    warn!(path = %path.display(), error = %e, "Failed to get file type, skipping");
                    self.record_failure(&path, format!("failed to get file type: {e}"));
                    continue;
                }
            };

            if file_type.is_dir() {
                self.flush_file_batch(&mut file_batch, callback)?;
                self.handle_directory(&path, callback)?;
            } else if file_type.is_file() {
                file_batch.push(path);
            } else if file_type.is_symlink() {
                self.flush_file_batch(&mut file_batch, callback)?;
                self.handle_symlink(&path, callback)?;
            }
        }
        self.flush_file_batch(&mut file_batch, callback)?;

        Ok(())
    }

    fn handle_directory<F>(&mut self, path: &Path, callback: &mut F) -> Result<()>
    where
        F: FnMut(FileEntry) -> Result<()>,
    {
        if let Some(include) = self.plugin_filter_decision(path, true, 0)
            && !include
        {
            return Ok(());
        }
        if self
            .pattern_matcher
            .should_exclude_dir(self.pattern_path(path))
        {
            return Ok(());
        }
        // Below-builtin fallback tier (negative priority): may veto after the
        // built-in matcher included the directory.
        if let Some(false) = self.plugin_filter_fallback_decision(path, true, 0) {
            return Ok(());
        }
        self.walk_dir(path, callback)
    }

    /// Process a run of regular files in parallel, emitting entries and
    /// collecting failures in directory order.
    ///
    /// Parallelism is bounded by `ScanOptions::parallelism`: unset uses the
    /// global rayon pool (the machine's available parallelism), `0`/`1` runs
    /// serially, and a larger value uses a dedicated pool of that size. Order
    /// is preserved because an indexed parallel `collect` writes results back
    /// in input order, so the emitted entry sequence matches a sequential walk.
    fn flush_file_batch<F>(&mut self, batch: &mut Vec<PathBuf>, callback: &mut F) -> Result<()>
    where
        F: FnMut(FileEntry) -> Result<()>,
    {
        if batch.is_empty() {
            return Ok(());
        }

        let outcomes: Vec<FileOutcome> = match self.opts.parallelism {
            Some(0) | Some(1) => batch
                .iter()
                .map(|path| self.process_file_entry(path))
                .collect(),
            _ => {
                self.ensure_pool()?;
                let this: &Self = self;
                match &self.pool {
                    Some(pool) => pool.install(|| {
                        batch
                            .par_iter()
                            .map(|path| this.process_file_entry(path))
                            .collect()
                    }),
                    None => batch
                        .par_iter()
                        .map(|path| this.process_file_entry(path))
                        .collect(),
                }
            }
        };
        batch.clear();

        for outcome in outcomes {
            match outcome {
                FileOutcome::Entry(entry) => callback(entry)?,
                FileOutcome::Failure(failure) => self.record_failure_owned(failure),
                FileOutcome::Skipped => {}
            }
        }
        Ok(())
    }

    /// Build the dedicated scan pool on first use when a bounded parallelism
    /// above one is configured. Unset or single-threaded parallelism keeps the
    /// global pool / serial path.
    fn ensure_pool(&mut self) -> Result<()> {
        if self.pool.is_some() {
            return Ok(());
        }
        let Some(threads) = self.opts.parallelism else {
            return Ok(());
        };
        if threads <= 1 {
            return Ok(());
        }
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("cce-scan-{i}"))
            .build()
            .map_err(|e| {
                crate::error::ScannerError::invalid_argument(format!(
                    "failed to build scan thread pool: {e}"
                ))
            })?;
        self.pool = Some(pool);
        Ok(())
    }

    /// Record the scan latency of a file that was filtered out.
    fn record_scan_filtered(&self, start: Instant) {
        if let Some(ref metrics) = self.scanner_metrics {
            metrics.record_scan(start.elapsed().as_secs_f64() * 1000.0, true, false);
        }
    }

    /// Apply filtering and content processing to one regular file.
    ///
    /// Takes `&self` so a run of files can be processed on the rayon pool;
    /// failures are returned (instead of recorded) so the caller can preserve
    /// directory order when it collects them.
    fn process_file_entry(&self, path: &Path) -> FileOutcome {
        let start = Instant::now();

        let metadata = match std::fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(error) => {
                warn!(
                    path = %path.display(),
                    error = %error,
                    "Failed to stat file for plugin filtering, skipping"
                );
                self.record_scan_filtered(start);
                return FileOutcome::Failure(ScanFailure {
                    path: path.to_path_buf(),
                    reason: format!("failed to stat file: {error}"),
                });
            }
        };
        let size = metadata.len();
        if let Some(include) = self.plugin_filter_decision(path, false, size) {
            if !include {
                self.record_scan_filtered(start);
                return FileOutcome::Skipped;
            }
            // The plugin forced inclusion. If the file is not recognizable
            // and no FormatParse plugin covers it, flag the mismatch so the
            // "Include" decision is not silently wasted.
            let info = cce_types::LanguageInfo::detect_from_path(&path.to_string_lossy());
            let has_format_plugin = self.plugin_registry.as_ref().is_some_and(|registry| {
                !registry
                    .get_plugins(
                        cce_plugin::PluginCapability::FormatParse,
                        Some(&path.to_string_lossy()),
                        None,
                    )
                    .is_empty()
            });
            if matches!(info.language, cce_types::language::Language::Unknown) && !has_format_plugin
            {
                tracing::info!(
                    path = %path.display(),
                    "File included by a plugin FileFilter decision but no parser handles it; it will not produce index content"
                );
            }
        } else if !self
            .pattern_matcher
            .should_include_file(self.pattern_path(path))
        {
            self.record_scan_filtered(start);
            return FileOutcome::Skipped;
        }

        // Below-builtin fallback tier (negative priority): may veto after the
        // built-in matcher included the file.
        if let Some(false) = self.plugin_filter_fallback_decision(path, false, size) {
            self.record_scan_filtered(start);
            return FileOutcome::Skipped;
        }

        match self.process_file_with_metadata(path, &metadata) {
            Ok(file_entry) => {
                let elapsed = start.elapsed().as_secs_f64() * 1000.0;
                let skipped = file_entry.content_hash.is_none();
                if let Some(ref metrics) = self.scanner_metrics {
                    metrics.record_scan(elapsed, false, skipped);
                    if file_entry.language_info.is_some() {
                        metrics.languages_detected_total.increment();
                    }
                }
                FileOutcome::Entry(file_entry)
            }
            Err(e) => {
                warn!(
                    path = %path.display(),
                    error = %e,
                    "Failed to process file, skipping"
                );
                FileOutcome::Failure(ScanFailure {
                    path: path.to_path_buf(),
                    reason: format!("failed to process file: {e}"),
                })
            }
        }
    }

    fn handle_symlink<F>(&mut self, path: &Path, callback: &mut F) -> Result<()>
    where
        F: FnMut(FileEntry) -> Result<()>,
    {
        if !self.opts.follow_symlinks {
            return Ok(());
        }

        if let Ok(target_path) = path.canonicalize() {
            if target_path.is_dir() {
                if self.path_tracker.is_visited(&target_path) {
                    warn!(
                        link = %path.display(),
                        target = %target_path.display(),
                        reason = "cycle_detected",
                        "Symlink target already visited, skipping to prevent cycle"
                    );
                    self.record_failure(
                        path,
                        format!(
                            "skipped symlink cycle: {} already visited",
                            target_path.display()
                        ),
                    );
                    return Ok(());
                }
                self.walk_dir(&target_path, callback)?;
            } else if target_path.is_file() {
                let start = Instant::now();

                if !self
                    .pattern_matcher
                    .should_include_file(self.pattern_path(&target_path))
                {
                    if let Some(ref metrics) = self.scanner_metrics {
                        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
                        metrics.record_scan(elapsed, true, false);
                    }
                    return Ok(());
                }

                match self.process_file(&target_path) {
                    Ok(file_entry) => {
                        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
                        let skipped = file_entry.content_hash.is_none();
                        if let Some(ref metrics) = self.scanner_metrics {
                            metrics.record_scan(elapsed, false, skipped);
                            if file_entry.language_info.is_some() {
                                metrics.languages_detected_total.increment();
                            }
                        }
                        callback(file_entry)?;
                    }
                    Err(e) => {
                        warn!(
                            link = %path.display(),
                            target = %target_path.display(),
                            error = %e,
                            "Failed to process symlink target"
                        );
                        self.record_failure(path, format!("failed to process symlink target: {e}"));
                    }
                }
            }
        } else {
            warn!(
                link = %path.display(),
                reason = "canonicalization_failed",
                "Failed to resolve symbolic link target"
            );
            self.record_failure(path, "failed to resolve symbolic link target");
        }

        Ok(())
    }

    fn process_file(&self, path: &Path) -> Result<FileEntry> {
        let metadata = std::fs::metadata(path)
            .map_err(|e| FSScanner::io_error("failed to get file metadata", path, e))?;
        self.process_file_with_metadata(path, &metadata)
    }

    fn process_file_with_metadata(
        &self,
        path: &Path,
        metadata: &std::fs::Metadata,
    ) -> Result<FileEntry> {
        let file_size = metadata.len();

        // Incremental scan: when a previous entry exists for the same
        // relative path with an identical (size, mtime) fingerprint, the
        // content cannot have changed under any mtime granularity coarser
        // than the delta — reuse the previously computed hash instead of
        // re-reading the file. Entries that previously carried no hash are
        // never reused (they fall through to the normal path).
        if let Some(previous) = self.previous_entries {
            let relative = PathBuf::from(cce_types::path::relativize(self.root_path, path));
            if let Some(prev) = previous.get(&relative) {
                let modified_unchanged = metadata
                    .modified()
                    .map(|modified| {
                        prev.modified == chrono::DateTime::<chrono::Utc>::from(modified)
                    })
                    .unwrap_or(false);
                if prev.size == file_size && modified_unchanged && prev.content_hash.is_some() {
                    if let Some(metrics) = &self.scanner_metrics {
                        metrics.record_hash_reuse();
                    }
                    return Ok(prev.clone());
                }
            }
        }

        // Check if file exceeds maximum size limit
        if let Some(max_size) = self.opts.max_file_size
            && file_size > max_size
        {
            tracing::warn!(
                path = %path.display(),
                file_size,
                max_size,
                "Skipping oversized file without content hash"
            );
            let modified = metadata.modified().map_err(|e| {
                warn!(
                    path = %path.display(),
                    error = %e,
                    "Failed to get modification time for oversized file"
                );
                e
            })?;

            return Ok(FileEntry {
                path: path.to_path_buf(),
                relative_path: PathBuf::from(cce_types::path::relativize(self.root_path, path)),
                size: file_size,
                modified: modified.into(),
                content_hash: None,
                language_info: None,
            });
        }

        self.file_processor
            .process_file_with_metadata(path, self.root_path, metadata)
    }
}

#[cfg(test)]
mod tests;
