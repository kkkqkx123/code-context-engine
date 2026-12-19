//! TypeScript tsconfig alias discovery and alias-target resolution.
//!
//! Walks ancestor directories to the nearest `tsconfig.json`, follows a
//! relative `extends` chain to its base config (tolerating comments and
//! trailing commas), and caches the compiler options' `baseUrl` and `paths`
//! (exact keys and single-star wildcard keys). Alias targets resolve to
//! project-relative paths so they stay isomorphic to file module paths.

use serde::Deserialize;
use std::path::{Path, PathBuf};

/// Code extensions stripped from alias targets so the result keeps the
/// extension-less module-path shape the JS family resolvers produce.
const CODE_EXTENSIONS: [&str; 7] = [".ts", ".tsx", ".d.ts", ".js", ".jsx", ".mjs", ".cjs"];

/// Raw `(baseUrl, paths, extends)` triple read from one tsconfig file.
type ParsedTsconfig = (
    Option<String>,
    Option<Vec<(String, Vec<String>)>>,
    Option<String>,
);

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CompilerOptions {
    base_url: Option<String>,
    paths: Option<std::collections::HashMap<String, Vec<String>>>,
    extends: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TsconfigJson {
    compiler_options: Option<CompilerOptions>,
    #[serde(default)]
    extends: Option<String>,
}

/// `baseUrl` + `paths` alias table discovered from one tsconfig.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TsconfigAliases {
    /// Directory of the tsconfig that defines the options: `baseUrl` and
    /// relative path targets are resolved against it.
    base_dir: PathBuf,
    base_url: Option<String>,
    /// (pattern, targets) pairs; a pattern holds at most one `*`.
    paths: Vec<(String, Vec<String>)>,
}

impl TsconfigAliases {
    /// Walk ancestor directories to the nearest `tsconfig.json`, following
    /// relative `extends` chains. Returns none when no readable config is
    /// found or it defines no usable `baseUrl`/`paths`.
    pub fn discover(from_dir: &Path) -> Option<Self> {
        let mut dir = Some(from_dir);
        while let Some(current) = dir {
            let candidate = current.join("tsconfig.json");
            if candidate.is_file()
                && let Some(aliases) = Self::load(&candidate)
            {
                return Some(aliases);
            }
            dir = current.parent();
        }
        None
    }

    fn load(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        let (base_url, paths, extends) = Self::parse(&text)?;
        let base_dir = path.parent()?.to_path_buf();
        let inherited = extends
            .as_deref()
            .map(|base| {
                if base.starts_with('.') {
                    let base_path = base_dir.join(base);
                    let base_path = normalize_tsconfig_path(&base_path);
                    Self::load(Path::new(&base_path)).unwrap_or_default()
                } else {
                    TsconfigAliases::default()
                }
            })
            .unwrap_or_default();
        let base_url = base_url.or(inherited.base_url);
        // Merge inherited paths with the child's: same-key entries in the
        // child win, inherited entries stay available otherwise.
        let mut merged = inherited.paths;
        for (key, targets) in paths.unwrap_or_default() {
            if let Some(slot) = merged.iter_mut().find(|(existing, _)| existing == &key) {
                slot.1 = targets;
            } else {
                merged.push((key, targets));
            }
        }
        if base_url.is_none() && merged.is_empty() {
            return None;
        }
        Some(Self {
            base_dir,
            base_url,
            paths: merged,
        })
    }

    /// Parse a tsconfig document tolerating comments and trailing commas.
    fn parse(text: &str) -> Option<ParsedTsconfig> {
        let cleaned = strip_json_comments(text);
        let cleaned = strip_trailing_commas(&cleaned);
        let doc: TsconfigJson = serde_json::from_str(&cleaned).ok()?;
        let options = doc.compiler_options;
        let extends = doc
            .extends
            .or(options.as_ref().and_then(|o| o.extends.clone()));
        let base_url = options.as_ref().and_then(|o| o.base_url.clone());
        let paths = options.and_then(|o| {
            o.paths
                .map(|m| m.into_iter().collect::<Vec<(String, Vec<String>)>>())
        });
        Some((base_url, paths, extends))
    }

    /// Resolve a non-relative specifier to a project-relative module path.
    ///
    /// Exact `paths` keys win over wildcard keys; among wildcards the
    /// longest matching prefix wins. Unmatched specifiers fall back to
    /// `baseUrl` joining.
    pub fn resolve(&self, specifier: &str, project_root: &Path) -> Option<String> {
        if specifier.is_empty() || specifier.starts_with('.') {
            // Relative specifiers never resolve through aliases.
            return None;
        }
        // Exact key.
        if let Some((_, targets)) = self.paths.iter().find(|(key, _)| key == specifier) {
            for target in targets {
                if let Some(resolved) = self.resolve_target(specifier, target, project_root) {
                    return Some(resolved);
                }
            }
            return None;
        }
        // Longest-prefix wildcard match: keys carry at most one `*`.
        // Ranking uses the literal prefix length (a catch-all `*` has an
        // empty prefix and must lose to any concrete prefix).
        let mut best: Option<(&str, &Vec<String>, usize, usize)> = None;
        for (key, targets) in &self.paths {
            let Some(star) = key.find('*') else {
                continue;
            };
            let prefix = &key[..star];
            let suffix = &key[star + 1..];
            if specifier.len() > prefix.len() + suffix.len()
                && specifier.starts_with(prefix)
                && specifier.ends_with(suffix)
            {
                let matched_len = specifier.len() - prefix.len() - suffix.len();
                if best.is_none_or(|(_, _, _, best_prefix_len)| prefix.len() > best_prefix_len) {
                    best = Some((prefix, targets, matched_len, prefix.len()));
                }
            }
        }
        if let Some((prefix, targets, matched_len, _)) = best {
            let substituted = &specifier[prefix.len()..prefix.len() + matched_len];
            for target in targets {
                if let Some(resolved) = self.resolve_target(substituted, target, project_root) {
                    return Some(resolved);
                }
            }
            return None;
        }
        // baseUrl fallback: specifier joined with the base directory.
        if let Some(base_url) = &self.base_url {
            let joined = self.base_dir.join(base_url).join(specifier);
            return self.to_project_relative(&joined, project_root);
        }
        None
    }

    /// Substitute the wildcard-matched segment into a path target.
    ///
    /// Path targets resolve against `baseUrl` (relative to the tsconfig
    /// directory), falling back to the tsconfig directory itself.
    fn resolve_target(
        &self,
        substituted: &str,
        target: &str,
        project_root: &Path,
    ) -> Option<String> {
        let filled = target.replace('*', substituted);
        let target_root = match &self.base_url {
            Some(base) => self.base_dir.join(base),
            None => self.base_dir.clone(),
        };
        let joined = target_root.join(&filled);
        self.to_project_relative(&joined, project_root)
    }

    /// Normalize a joined filesystem path to the project-relative,
    /// extension-less posix module-path shape.
    fn to_project_relative(&self, path: &Path, project_root: &Path) -> Option<String> {
        let normalized_abs = normalize_tsconfig_path(path);
        let root = project_root.to_string_lossy().replace('\\', "/");
        let root = root.trim_end_matches('/');
        let relative = normalized_abs
            .strip_prefix(root)
            .and_then(|s| s.strip_prefix('/'))
            .filter(|s| !s.is_empty() && !s.starts_with(".."))?;
        Some(strip_code_extension(relative).to_string())
    }
}

impl Default for TsconfigAliases {
    fn default() -> Self {
        Self {
            base_dir: PathBuf::new(),
            base_url: None,
            paths: Vec::new(),
        }
    }
}

/// Normalize `.`/`..` segments of a posix-style path string.
fn normalize_tsconfig_path(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for segment in text.split('/') {
        match segment {
            "." => {}
            ".." => {
                parts.pop();
            }
            "" => {}
            _ => parts.push(segment),
        }
    }
    let joined = parts.join("/");
    // Preserve the leading slash of absolute paths; relative targets stay
    // relative.
    if text.starts_with('/') {
        format!("/{joined}")
    } else {
        joined
    }
}

fn strip_code_extension(path: &str) -> &str {
    CODE_EXTENSIONS
        .iter()
        .find(|ext| path.ends_with(*ext))
        .map(|ext| &path[..path.len() - ext.len()])
        .unwrap_or(path)
}

/// Remove `//` and `/* */` comments outside string literals.
fn strip_json_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    let mut escaped = false;
    while let Some(ch) = chars.next() {
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => {
                in_string = true;
                out.push(ch);
            }
            '/' => match chars.peek() {
                Some('/') => {
                    for skip in chars.by_ref() {
                        if skip == '\n' {
                            out.push('\n');
                            break;
                        }
                    }
                }
                Some('*') => {
                    chars.next();
                    loop {
                        match chars.next() {
                            Some('*') if chars.peek() == Some(&'/') => {
                                chars.next();
                                break;
                            }
                            Some(_) => {}
                            None => break,
                        }
                    }
                }
                _ => out.push(ch),
            },
            _ => out.push(ch),
        }
    }
    out
}

/// Remove trailing commas before `}` or `]`.
fn strip_trailing_commas(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    let mut escaped = false;
    while let Some(ch) = chars.next() {
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        if ch == '"' {
            in_string = true;
            out.push(ch);
            continue;
        }
        if ch == ',' {
            // Drop the comma when the next non-whitespace char closes a
            // container (trailing comma tolerance).
            let rest: String = chars.clone().collect();
            let next_non_ws = rest.chars().find(|c| !c.is_whitespace());
            if next_non_ws == Some('}') || next_non_ws == Some(']') {
                continue;
            }
            out.push(ch);
            continue;
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(path: &Path, content: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create tsconfig fixture dir");
        }
        fs::write(path, content).expect("write tsconfig fixture");
    }

    fn project_root() -> (tempdir::TempDirGuard, PathBuf) {
        let guard = tempdir::TempDirGuard::new("cce-tsconfig-test");
        let root = guard.path().to_path_buf();
        (guard, root)
    }

    // Minimal scoped temp directory helper so tests can build real
    // tsconfig trees on disk without external crates.
    mod tempdir {
        use std::fs;
        use std::path::{Path, PathBuf};
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT_ID: AtomicU64 = AtomicU64::new(0);

        pub struct TempDirGuard {
            root: PathBuf,
        }

        impl TempDirGuard {
            pub fn new(label: &str) -> Self {
                let base = std::env::temp_dir().join(format!(
                    "cce-{label}-{}-{}",
                    std::process::id(),
                    NEXT_ID.fetch_add(1, Ordering::Relaxed)
                ));
                fs::create_dir_all(&base).expect("create temp dir");
                Self { root: base }
            }

            pub fn path(&self) -> &Path {
                &self.root
            }
        }

        impl Drop for TempDirGuard {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.root);
            }
        }
    }

    #[test]
    fn parses_comments_and_trailing_commas() {
        let (_guard, root) = project_root();
        let src = root.join("src");
        write(
            &root.join("tsconfig.json"),
            r#"{
        // line comment
        "compilerOptions": {
            "baseUrl": "./src", /* block
               comment */
            "paths": {
                "@app/*": ["app/*"],
                "@util": ["util/index.ts"],
            },
        },
    }"#,
        );
        assert!(
            root.join("tsconfig.json").is_file(),
            "fixture tsconfig.json missing after write"
        );
        let aliases = TsconfigAliases::discover(&src).expect("aliases discovered");
        assert_eq!(
            aliases.resolve("@app/widgets", &root),
            Some("src/app/widgets".to_string())
        );
        // Exact key target keeps its own filename, minus the extension.
        assert_eq!(
            aliases.resolve("@util", &root),
            Some("src/util/index".to_string())
        );
    }

    #[test]
    fn follows_relative_extends_chain() {
        let (_guard, root) = project_root();
        let src = root.join("src");
        write(
            &root.join("tsconfig.base.json"),
            r#"{
        "compilerOptions": {
            "baseUrl": ".",
            "paths": { "@base/*": ["packages/*"] }
        }
    }"#,
        );
        write(
            &root.join("tsconfig.json"),
            r#"{
        // extends relative to this file's directory
        "extends": "./tsconfig.base.json",
        "compilerOptions": {
            "paths": { "@local/*": ["local/*"] }
        }
    }"#,
        );
        let aliases = TsconfigAliases::discover(&src).expect("aliases discovered");
        assert_eq!(
            aliases.resolve("@local/core", &root),
            Some("local/core".to_string())
        );
        assert_eq!(
            aliases.resolve("@base/core", &root),
            Some("packages/core".to_string())
        );
    }

    #[test]
    fn wildcard_longest_prefix_wins() {
        let (_guard, root) = project_root();
        let src = root.join("src");
        write(
            &root.join("tsconfig.json"),
            r#"{
        "compilerOptions": {
            "baseUrl": ".",
            "paths": {
                "*": ["shared/*"],
                "@app/*": ["app/*"],
                "@app/deep/*": ["deep/*"]
            }
        }
    }"#,
        );
        let aliases = TsconfigAliases::discover(&src).expect("aliases discovered");
        // Longest matching prefix beats the shorter and catch-all keys.
        assert_eq!(
            aliases.resolve("@app/deep/widget", &root),
            Some("deep/widget".to_string())
        );
        assert_eq!(
            aliases.resolve("@app/widget", &root),
            Some("app/widget".to_string())
        );
        assert_eq!(
            aliases.resolve("misc", &root),
            Some("shared/misc".to_string())
        );
    }

    #[test]
    fn base_url_fallback_without_paths_match() {
        let (_guard, root) = project_root();
        let src = root.join("src");
        write(
            &root.join("tsconfig.json"),
            r#"{
        "compilerOptions": { "baseUrl": "./src" }
    }"#,
        );
        let aliases = TsconfigAliases::discover(&src).expect("aliases discovered");
        assert_eq!(
            aliases.resolve("util/reader", &root),
            Some("src/util/reader".to_string())
        );
        // Relative specifiers never resolve through aliases.
        assert!(aliases.resolve("./local", &root).is_none());
    }
}
