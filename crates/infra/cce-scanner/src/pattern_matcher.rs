//! Pattern matching for file filtering
//!
//! This module provides glob pattern matching functionality for include/exclude
//! patterns in file system scanning. It supports both simple globs and
//! recursive globstar patterns (**).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tracing::{debug, warn};

use crate::ignore::{IgnoreMatcher, IgnoreStack};
use cce_utils::Glob;

/// Options for loading pattern matcher
#[derive(Debug, Clone, Default)]
pub struct PatternLoadOptions {
    /// Include patterns (glob patterns)
    pub include_patterns: Vec<String>,
    /// Exclude patterns (glob patterns)
    pub exclude_patterns: Vec<String>,
    /// Whether to respect .gitignore files
    pub respect_gitignore: bool,
    /// Additional .gitignore-style patterns
    pub gitignore_patterns: Vec<String>,
    /// Path to .gitignore file (if not in root)
    pub gitignore_path: Option<PathBuf>,
}

/// Engine-owned directory under a project root holding spools, parse caches
/// and exported NL documents. It is never user source code and must stay
/// excluded regardless of user-configured include or exclude patterns.
pub const ENGINE_INTERNAL_DIR: &str = ".cce";

/// Whether a scan-relative path starts inside the engine-owned directory.
fn is_engine_internal_path(path: &Path) -> bool {
    path.components()
        .next()
        .is_some_and(|component| component.as_os_str() == ENGINE_INTERNAL_DIR)
}

/// Pattern matcher for file filtering
///
/// Combines include patterns, exclude patterns, and gitignore matching
/// to determine whether files and directories should be processed.
#[derive(Debug, Clone, Default)]
pub struct PatternMatcher {
    /// Include patterns (compiled globs)
    include_patterns: Vec<Glob>,
    /// Exclude patterns (compiled globs)
    exclude_patterns: Vec<Glob>,
    /// Gitignore matcher (optional)
    gitignore: Option<IgnoreMatcher>,
    /// Stacked per-directory ignore matchers, preferred over the single
    /// root matcher when nested ignore files are respected
    ignore_stack: Option<Arc<IgnoreStack>>,
    /// Glob patterns that failed to compile and were dropped.
    /// Dropped excludes widen the indexed set, dropped includes narrow
    /// it: either way the scanned set drifts, so callers surface these.
    dropped_globs: Vec<String>,
    /// Ignore-file load failure, if the configured ignore file could not
    /// be applied at all.
    ignore_load_error: Option<String>,
    /// Memoized `IgnoreMatcher::is_ignored` verdicts, keyed by the queried
    /// path. The walker tests each ancestor directory for every file beneath
    /// it, and directory-only patterns force a `stat` per query; caching the
    /// per-path verdict keeps the ignore check proportional to distinct paths
    /// instead of files × depth. Shared across the scan and safe under the
    /// parallel file walk.
    ignore_cache: Arc<Mutex<HashMap<PathBuf, bool>>>,
}

impl PatternMatcher {
    /// Compile glob patterns, warning about (and skipping) invalid ones.
    /// Returns the compiled globs plus the raw patterns that were dropped.
    fn compile_globs(patterns: Vec<String>, kind: &str) -> (Vec<Glob>, Vec<String>) {
        let mut dropped = Vec::new();
        let compiled = patterns
            .into_iter()
            .filter_map(|p| match Glob::new(&p) {
                Ok(glob) => Some(glob),
                Err(e) => {
                    warn!(
                        pattern = %p,
                        kind,
                        error = %e,
                        "Invalid glob pattern skipped"
                    );
                    dropped.push(format!("{kind}:{p}"));
                    None
                }
            })
            .collect();
        (compiled, dropped)
    }

    /// Create a new pattern matcher
    pub fn new(include_patterns: Vec<String>, exclude_patterns: Vec<String>) -> Self {
        Self::with_gitignore(include_patterns, exclude_patterns, None)
    }

    /// Create a new pattern matcher with gitignore support
    pub fn with_gitignore(
        include_patterns: Vec<String>,
        exclude_patterns: Vec<String>,
        gitignore: Option<IgnoreMatcher>,
    ) -> Self {
        let (include_patterns, mut dropped) = Self::compile_globs(include_patterns, "include");
        let (exclude_patterns, mut dropped_exclude) =
            Self::compile_globs(exclude_patterns, "exclude");
        dropped.append(&mut dropped_exclude);
        Self {
            include_patterns,
            exclude_patterns,
            gitignore,
            ignore_stack: None,
            dropped_globs: dropped,
            ignore_load_error: None,
            ignore_cache: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Load pattern matcher from options
    ///
    /// This method handles loading .gitignore files and merging custom patterns.
    /// Nested ignore files below the root are stacked on the composed root
    /// matcher when ignore files are respected, so deeper rules override
    /// shallower ones; otherwise only the single root matcher applies.
    pub fn from_options(opts: &PatternLoadOptions, root_path: &Path) -> Self {
        let (gitignore, ignore_load_error) = Self::load_ignore(opts, root_path);
        let mut matcher = Self::with_gitignore(
            opts.include_patterns.clone(),
            opts.exclude_patterns.clone(),
            gitignore,
        );
        matcher.ignore_load_error = ignore_load_error;
        if opts.respect_gitignore {
            let root = matcher
                .gitignore
                .clone()
                .unwrap_or_else(|| IgnoreMatcher::new(Vec::new(), root_path));
            matcher.ignore_stack = Some(Arc::new(IgnoreStack::new(
                root_path.to_path_buf(),
                root,
                vec![".gitignore".to_string()],
            )));
        }
        matcher
    }

    /// Load ignore matcher from options
    fn load_ignore(
        opts: &PatternLoadOptions,
        root_path: &Path,
    ) -> (Option<IgnoreMatcher>, Option<String>) {
        if !opts.respect_gitignore && opts.gitignore_patterns.is_empty() {
            return (None, None);
        }

        let mut matcher = None;
        let mut load_error = None;

        if opts.respect_gitignore {
            let ignore_path = if let Some(ref path) = opts.gitignore_path {
                path.clone()
            } else {
                root_path.join(".gitignore")
            };

            let path_display = ignore_path.display().to_string();

            if ignore_path.exists() {
                match IgnoreMatcher::from_file(&ignore_path) {
                    Ok(file_matcher) => {
                        debug!(
                            path = %path_display,
                            patterns_count = file_matcher.pattern_count(),
                            "Loaded ignore file"
                        );
                        matcher = Some(file_matcher);
                    }
                    Err(e) => {
                        warn!(
                            path = %path_display,
                            error = %e,
                            "Failed to load ignore file; its patterns are not applied"
                        );
                        load_error =
                            Some(format!("failed to load ignore file {path_display}: {e}"));
                    }
                }
            } else {
                debug!(path = %path_display, "ignore file not found");
            }
        }

        // Merge custom gitignore patterns
        if !opts.gitignore_patterns.is_empty() {
            let custom_matcher = IgnoreMatcher::new(opts.gitignore_patterns.clone(), root_path);
            match matcher {
                Some(mut m) => {
                    m.merge(custom_matcher);
                    matcher = Some(m);
                }
                None => matcher = Some(custom_matcher),
            }
        }

        (matcher, load_error)
    }

    /// Memoized ignore verdict for the given path.
    ///
    /// Routes through the stacked per-directory matchers when nested ignore
    /// files are respected, otherwise through the single root matcher.
    /// The lock is not held while computing: a concurrent duplicate
    /// computation is idempotent, and releasing it lets distinct paths (for
    /// example the per-file path) be evaluated in parallel.
    fn is_ignored_cached(&self, path: &Path) -> bool {
        if let Some(verdict) = self
            .ignore_cache
            .lock()
            .expect("pattern ignore cache poisoned")
            .get(path)
        {
            return *verdict;
        }
        let verdict = if let Some(stack) = &self.ignore_stack {
            stack.is_ignored(path)
        } else if let Some(matcher) = &self.gitignore {
            matcher.is_ignored(path)
        } else {
            false
        };
        self.ignore_cache
            .lock()
            .expect("pattern ignore cache poisoned")
            .insert(path.to_path_buf(), verdict);
        verdict
    }

    /// Check if a file should be included based on patterns
    ///
    /// # Logic
    /// 1. If include patterns exist, file must match at least one
    /// 2. File must not match any exclude pattern
    /// 3. File must not be ignored by gitignore
    pub fn should_include_file(&self, path: &Path) -> bool {
        if is_engine_internal_path(path) {
            return false;
        }

        // Check include patterns first
        if !self.include_patterns.is_empty() {
            let matched = self.match_any(path, &self.include_patterns);

            if !matched {
                return false;
            }
        }

        // Check exclude patterns
        if self.match_any(path, &self.exclude_patterns) {
            return false;
        }

        // Check ignore files (stacked when nested rules are respected)
        if self.gitignore.is_some() || self.ignore_stack.is_some() {
            if self.is_ignored_cached(path) {
                return false;
            }

            // Check parent directories
            let mut current = path.parent();
            while let Some(parent) = current {
                if self.is_ignored_cached(parent) {
                    return false;
                }
                current = parent.parent();
            }
        }

        true
    }

    /// Check if a directory should be excluded
    ///
    /// Directories are excluded if they match exclude patterns or gitignore
    pub fn should_exclude_dir(&self, path: &Path) -> bool {
        if is_engine_internal_path(path) {
            return true;
        }

        // Check exclude patterns
        if self.match_any(path, &self.exclude_patterns) {
            return true;
        }

        // Check ignore files (stacked when nested rules are respected)
        if (self.gitignore.is_some() || self.ignore_stack.is_some()) && self.is_ignored_cached(path)
        {
            return true;
        }

        false
    }

    /// Match a path against a compiled glob pattern
    fn match_glob(&self, path: &Path, glob: &Glob) -> bool {
        glob.is_match(path)
    }

    /// Match a path against a list of compiled globs
    fn match_any(&self, path: &Path, globs: &[Glob]) -> bool {
        globs.iter().any(|g| self.match_glob(path, g))
    }

    /// Get include patterns count
    pub fn include_pattern_count(&self) -> usize {
        self.include_patterns.len()
    }

    /// Get exclude patterns count
    pub fn exclude_pattern_count(&self) -> usize {
        self.exclude_patterns.len()
    }

    /// Get root-level gitignore pattern count
    pub fn gitignore_pattern_count(&self) -> usize {
        self.gitignore
            .as_ref()
            .map(|m| m.pattern_count())
            .unwrap_or(0)
    }

    /// Raw glob patterns that failed to compile and were dropped.
    pub fn dropped_globs(&self) -> &[String] {
        &self.dropped_globs
    }

    /// Ignore-file load failure, if the configured ignore file was skipped.
    pub fn ignore_load_error(&self) -> Option<&str> {
        self.ignore_load_error.as_deref()
    }

    /// Invalid gitignore patterns that compile to never-match entries.
    pub fn invalid_gitignore_patterns(&self) -> usize {
        self.gitignore
            .as_ref()
            .map(|m| m.invalid_pattern_count())
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn create_matcher(include: Vec<String>, exclude: Vec<String>, _root: &Path) -> PatternMatcher {
        PatternMatcher::new(include, exclude)
    }

    #[test]
    fn test_should_include_file_no_patterns() {
        let temp_dir = TempDir::new().unwrap();
        let matcher = create_matcher(vec![], vec![], temp_dir.path());

        assert!(matcher.should_include_file(Path::new("test.txt")));
        assert!(matcher.should_include_file(Path::new("any/file.rs")));
    }

    #[test]
    fn test_should_include_file_with_include_pattern() {
        let temp_dir = TempDir::new().unwrap();
        let matcher = create_matcher(vec!["*.rs".to_string()], vec![], temp_dir.path());

        assert!(matcher.should_include_file(Path::new("test.rs")));
        assert!(!matcher.should_include_file(Path::new("test.txt")));
    }

    #[test]
    fn test_should_include_file_with_exclude_pattern() {
        let temp_dir = TempDir::new().unwrap();
        let matcher = create_matcher(vec![], vec!["*.log".to_string()], temp_dir.path());

        assert!(!matcher.should_include_file(Path::new("test.log")));
        assert!(matcher.should_include_file(Path::new("test.rs")));
    }

    #[test]
    fn test_should_include_file_include_and_exclude() {
        let temp_dir = TempDir::new().unwrap();
        let matcher = create_matcher(
            vec!["*.rs".to_string()],
            vec!["test.rs".to_string()],
            temp_dir.path(),
        );

        assert!(!matcher.should_include_file(Path::new("test.rs")));
        assert!(matcher.should_include_file(Path::new("other.rs")));
        assert!(!matcher.should_include_file(Path::new("test.txt")));
    }

    #[test]
    fn test_should_include_file_recursive_globstar() {
        let temp_dir = TempDir::new().unwrap();
        let matcher = create_matcher(vec!["**/*.rs".to_string()], vec![], temp_dir.path());

        assert!(matcher.should_include_file(Path::new("test.rs")));
        assert!(matcher.should_include_file(Path::new("src/test.rs")));
        assert!(matcher.should_include_file(Path::new("src/nested/deep/file.rs")));
        assert!(!matcher.should_include_file(Path::new("test.txt")));
    }

    #[test]
    fn test_should_exclude_dir() {
        let temp_dir = TempDir::new().unwrap();
        let matcher = create_matcher(vec![], vec!["node_modules".to_string()], temp_dir.path());

        assert!(matcher.should_exclude_dir(Path::new("node_modules")));
        assert!(!matcher.should_exclude_dir(Path::new("src")));
    }

    #[test]
    fn test_should_include_file_with_gitignore() {
        let temp_dir = TempDir::new().unwrap();

        // Create gitignore file
        let gitignore_path = temp_dir.path().join(".gitignore");
        std::fs::write(&gitignore_path, "*.ignored\n").unwrap();

        let gitignore = IgnoreMatcher::from_file(&gitignore_path).unwrap();
        let matcher = PatternMatcher::with_gitignore(vec![], vec![], Some(gitignore));

        assert!(!matcher.should_include_file(&temp_dir.path().join("test.ignored")));
        assert!(matcher.should_include_file(&temp_dir.path().join("test.txt")));
    }

    #[test]
    fn test_should_exclude_dir_with_gitignore() {
        let temp_dir = TempDir::new().unwrap();

        let target_dir = temp_dir.path().join("target");
        std::fs::create_dir(&target_dir).unwrap();

        let gitignore = IgnoreMatcher::new(vec!["target/".to_string()], temp_dir.path());
        let matcher = PatternMatcher::with_gitignore(vec![], vec![], Some(gitignore));

        assert!(matcher.should_exclude_dir(&target_dir));
        assert!(!matcher.should_exclude_dir(&temp_dir.path().join("src")));
    }

    #[test]
    fn test_pattern_counts() {
        let temp_dir = TempDir::new().unwrap();
        let matcher = create_matcher(
            vec!["*.rs".to_string(), "*.toml".to_string()],
            vec!["target".to_string()],
            temp_dir.path(),
        );

        assert_eq!(matcher.include_pattern_count(), 2);
        assert_eq!(matcher.exclude_pattern_count(), 1);
        assert_eq!(matcher.gitignore_pattern_count(), 0);
    }

    #[test]
    fn test_from_options_no_ignore() {
        let temp_dir = TempDir::new().unwrap();
        let opts = PatternLoadOptions {
            include_patterns: vec!["*.rs".to_string()],
            exclude_patterns: vec!["*.log".to_string()],
            respect_gitignore: false,
            gitignore_patterns: vec![],
            gitignore_path: None,
        };

        let matcher = PatternMatcher::from_options(&opts, temp_dir.path());
        assert_eq!(matcher.include_pattern_count(), 1);
        assert_eq!(matcher.exclude_pattern_count(), 1);
        assert_eq!(matcher.gitignore_pattern_count(), 0);
    }

    #[test]
    fn test_from_options_with_gitignore_file() {
        let temp_dir = TempDir::new().unwrap();

        // Create gitignore file
        let gitignore_path = temp_dir.path().join(".gitignore");
        std::fs::write(&gitignore_path, "*.ignored\n").unwrap();

        let opts = PatternLoadOptions {
            include_patterns: vec![],
            exclude_patterns: vec![],
            respect_gitignore: true,
            gitignore_patterns: vec![],
            gitignore_path: None,
        };

        let matcher = PatternMatcher::from_options(&opts, temp_dir.path());
        assert!(matcher.gitignore_pattern_count() > 0);
        assert!(!matcher.should_include_file(&temp_dir.path().join("test.ignored")));
    }

    #[test]
    fn test_from_options_with_custom_patterns() {
        let temp_dir = TempDir::new().unwrap();

        let opts = PatternLoadOptions {
            include_patterns: vec![],
            exclude_patterns: vec![],
            respect_gitignore: false,
            gitignore_patterns: vec!["*.tmp".to_string(), "build/".to_string()],
            gitignore_path: None,
        };

        let matcher = PatternMatcher::from_options(&opts, temp_dir.path());
        assert_eq!(matcher.gitignore_pattern_count(), 2);
        assert!(!matcher.should_include_file(&temp_dir.path().join("test.tmp")));

        // Create the build directory so is_dir() returns true
        let build_dir = temp_dir.path().join("build");
        std::fs::create_dir(&build_dir).unwrap();
        assert!(matcher.should_exclude_dir(&build_dir));
    }

    #[test]
    fn test_from_options_merge_gitignore_and_custom() {
        let temp_dir = TempDir::new().unwrap();

        // Create gitignore file
        let gitignore_path = temp_dir.path().join(".gitignore");
        std::fs::write(&gitignore_path, "*.log\n").unwrap();

        let opts = PatternLoadOptions {
            include_patterns: vec![],
            exclude_patterns: vec![],
            respect_gitignore: true,
            gitignore_patterns: vec!["*.tmp".to_string()],
            gitignore_path: None,
        };

        let matcher = PatternMatcher::from_options(&opts, temp_dir.path());
        // Should have patterns from both gitignore file and custom patterns
        assert!(matcher.gitignore_pattern_count() >= 2);
        assert!(!matcher.should_include_file(&temp_dir.path().join("test.log")));
        assert!(!matcher.should_include_file(&temp_dir.path().join("test.tmp")));
    }

    #[test]
    fn test_engine_internal_directory_is_always_excluded() {
        let matcher = PatternMatcher::new(
            vec!["**/*.json".to_string(), "**/*.rs".to_string()],
            Vec::new(),
        );
        assert!(matcher.should_exclude_dir(Path::new(".cce")));
        assert!(matcher.should_exclude_dir(Path::new(".cce/parse-input-cache-1-1")));
        assert!(
            !matcher.should_include_file(Path::new(".cce/parse-input-cache-1-1/manifest.json"))
        );
        assert!(!matcher.should_include_file(Path::new(".cce/nl_docs/src/main.rs.md")));
        assert!(matcher.should_include_file(Path::new("src/main.rs")));
    }
}
