//! Symbol resolution configuration
//!
//! Centralizes all tuning knobs for the symbol resolution pipeline that were
//! previously hard-coded as constants scattered across `cce-relation` and
//! `cce-parser-core`.

use serde::{Deserialize, Serialize};

use crate::validation::{Validate, ValidationResult};
use cce_types::error::config::ConfigValidationError;

fn default_max_reexport_chain_depth() -> usize {
    5
}

fn default_max_scope_chain_depth() -> usize {
    100
}

fn default_resolution_cache_size() -> usize {
    4096
}

fn default_wildcard_cache_size() -> usize {
    4096
}

fn default_max_wildcard_expansion_size() -> usize {
    1000
}

fn default_disable_wildcard_expansion() -> bool {
    false
}

fn default_module_workset_entries() -> usize {
    128
}

fn default_name_bucket_workset_entries() -> usize {
    4096
}

fn default_global_index_workset_entries() -> usize {
    4096
}

fn default_name_candidates_per_bucket() -> usize {
    65536
}

fn default_module_workset_bytes() -> u64 {
    96 * 1024 * 1024
}

fn default_name_bucket_workset_bytes() -> u64 {
    64 * 1024 * 1024
}

fn default_linear_growth_warn_entries() -> usize {
    100_000
}

/// Configuration for the symbol resolution pipeline.
///
/// All fields have deterministic defaults matching the previous hard-coded
/// constants so existing installations keep identical behaviour without
/// configuration changes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SymbolResolutionConfig {
    /// Maximum number of hops a re-export chain may follow.
    ///
    /// Chains longer than this are treated as unresolvable, bounding work
    /// and breaking cycles. Previous constant `REEXPORT_MAX_CHAIN_DEPTH = 5`.
    #[serde(default = "default_max_reexport_chain_depth")]
    pub max_reexport_chain_depth: usize,

    /// Maximum depth of the scope chain walked during local resolution.
    ///
    /// Previous hard limit `100` in `LocalSymbolTable::build_scope_chain`
    /// and `RelationResolver::build_scope_chain_from_map`.
    #[serde(default = "default_max_scope_chain_depth")]
    pub max_scope_chain_depth: usize,

    /// Maximum number of entries in the positive and negative resolution caches.
    ///
    /// Previous constant `RESOLUTION_CACHE_CAPACITY = 4096`.
    #[serde(default = "default_resolution_cache_size")]
    pub resolution_cache_size: usize,

    /// Maximum number of entries in the wildcard expansion cache.
    ///
    /// Decoupled from `resolution_cache_size` so tuning the positive cache
    /// no longer drags the wildcard cache along. Eviction drops whole files
    /// and rebuilds on demand, so the bound only costs recomputation.
    #[serde(default = "default_wildcard_cache_size")]
    pub wildcard_cache_size: usize,

    /// Maximum number of symbols a single wildcard import may expand to.
    ///
    /// Prevents pathological `import *` from materialising tens of thousands
    /// of candidates. `0` is treated as unlimited but validated against.
    #[serde(default = "default_max_wildcard_expansion_size")]
    pub max_wildcard_expansion_size: usize,

    /// When true, wildcard import expansion is disabled entirely.
    #[serde(default = "default_disable_wildcard_expansion")]
    pub disable_wildcard_expansion: bool,

    /// Number of module records kept resident by a disk-backed build view.
    #[serde(default = "default_module_workset_entries")]
    pub module_workset_entries: usize,

    /// Number of `(name, arity)` buckets kept resident by a disk-backed build view.
    #[serde(default = "default_name_bucket_workset_entries")]
    pub name_bucket_workset_entries: usize,

    /// Number of qualified global/namespace keys kept resident per LRU.
    #[serde(default = "default_global_index_workset_entries")]
    pub global_index_workset_entries: usize,

    /// Maximum number of candidates retained in one `(name, arity)` bucket.
    ///
    /// Exceeding the limit aborts the build instead of silently dropping
    /// resolution candidates.
    #[serde(default = "default_name_candidates_per_bucket")]
    pub max_name_candidates_per_bucket: usize,

    /// Estimated byte budget for resident module records.
    #[serde(default = "default_module_workset_bytes")]
    pub module_workset_bytes: u64,

    /// Estimated byte budget for resident `(name, arity)` candidate buckets.
    #[serde(default = "default_name_bucket_workset_bytes")]
    pub name_bucket_workset_bytes: u64,
    /// Entry count that arms the linear-growth warning for the two
    /// file-scaled symbol containers (per-file contribution table,
    /// file-to-package routing). Zero disables the warning.
    ///
    /// The counts themselves are the manifest record; the warning only
    /// logs and tallies, never evicts: these containers feed correctness.
    #[serde(default = "default_linear_growth_warn_entries")]
    pub linear_growth_warn_entries: usize,
}

impl Default for SymbolResolutionConfig {
    fn default() -> Self {
        Self {
            max_reexport_chain_depth: default_max_reexport_chain_depth(),
            max_scope_chain_depth: default_max_scope_chain_depth(),
            resolution_cache_size: default_resolution_cache_size(),
            wildcard_cache_size: default_wildcard_cache_size(),
            max_wildcard_expansion_size: default_max_wildcard_expansion_size(),
            disable_wildcard_expansion: default_disable_wildcard_expansion(),
            module_workset_entries: default_module_workset_entries(),
            name_bucket_workset_entries: default_name_bucket_workset_entries(),
            global_index_workset_entries: default_global_index_workset_entries(),
            max_name_candidates_per_bucket: default_name_candidates_per_bucket(),
            module_workset_bytes: default_module_workset_bytes(),
            name_bucket_workset_bytes: default_name_bucket_workset_bytes(),
            linear_growth_warn_entries: default_linear_growth_warn_entries(),
        }
    }
}

impl Validate for SymbolResolutionConfig {
    fn validate_structured(&self) -> ValidationResult {
        let mut errors = Vec::new();
        if self.max_reexport_chain_depth == 0 {
            errors.push(ConfigValidationError::invalid_field(
                "symbol_resolution.max_reexport_chain_depth",
                "must be greater than 0",
            ));
        }
        if self.max_scope_chain_depth == 0 {
            errors.push(ConfigValidationError::invalid_field(
                "symbol_resolution.max_scope_chain_depth",
                "must be greater than 0",
            ));
        }
        if self.resolution_cache_size == 0 {
            errors.push(ConfigValidationError::invalid_field(
                "symbol_resolution.resolution_cache_size",
                "must be greater than 0",
            ));
        }
        if self.wildcard_cache_size == 0 {
            errors.push(ConfigValidationError::invalid_field(
                "symbol_resolution.wildcard_cache_size",
                "must be greater than 0",
            ));
        }
        if !self.disable_wildcard_expansion && self.max_wildcard_expansion_size == 0 {
            errors.push(ConfigValidationError::invalid_field(
                "symbol_resolution.max_wildcard_expansion_size",
                "must be greater than 0 when wildcard expansion is enabled",
            ));
        }
        for (field, value) in [
            ("module_workset_entries", self.module_workset_entries as u64),
            (
                "name_bucket_workset_entries",
                self.name_bucket_workset_entries as u64,
            ),
            (
                "global_index_workset_entries",
                self.global_index_workset_entries as u64,
            ),
            (
                "max_name_candidates_per_bucket",
                self.max_name_candidates_per_bucket as u64,
            ),
            ("module_workset_bytes", self.module_workset_bytes),
            ("name_bucket_workset_bytes", self.name_bucket_workset_bytes),
        ] {
            if value == 0 {
                errors.push(ConfigValidationError::invalid_field(
                    format!("symbol_resolution.{field}"),
                    "must be greater than 0",
                ));
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(ConfigValidationError::multiple(errors))
        }
    }
}

impl SymbolResolutionConfig {
    /// Create with default values.
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a config tuned for small codebases.
    pub fn small_codebase() -> Self {
        Self {
            max_reexport_chain_depth: 8,
            max_scope_chain_depth: 150,
            resolution_cache_size: 8192,
            wildcard_cache_size: 8192,
            max_wildcard_expansion_size: 2000,
            disable_wildcard_expansion: false,
            ..Self::default()
        }
    }

    /// Create a config tuned for large codebases.
    pub fn large_codebase() -> Self {
        Self {
            max_reexport_chain_depth: 3,
            max_scope_chain_depth: 50,
            resolution_cache_size: 2048,
            wildcard_cache_size: 2048,
            max_wildcard_expansion_size: 500,
            disable_wildcard_expansion: false,
            ..Self::default()
        }
    }

    /// Create a disabled-wildcard variant.
    pub fn without_wildcard() -> Self {
        Self {
            disable_wildcard_expansion: true,
            ..Self::default()
        }
    }

    /// Memory-constrained preset for small build workers.
    pub fn low_memory() -> Self {
        Self {
            module_workset_entries: 32,
            name_bucket_workset_entries: 256,
            global_index_workset_entries: 512,
            max_name_candidates_per_bucket: 16384,
            module_workset_bytes: 16 * 1024 * 1024,
            name_bucket_workset_bytes: 16 * 1024 * 1024,
            resolution_cache_size: 1024,
            wildcard_cache_size: 1024,
            max_wildcard_expansion_size: 200,
            ..Self::default()
        }
    }

    /// High-throughput preset for dedicated indexing nodes.
    pub fn high_throughput() -> Self {
        Self {
            module_workset_entries: 256,
            name_bucket_workset_entries: 4096,
            global_index_workset_entries: 8192,
            max_name_candidates_per_bucket: 131072,
            module_workset_bytes: 192 * 1024 * 1024,
            name_bucket_workset_bytes: 128 * 1024 * 1024,
            resolution_cache_size: 2048,
            wildcard_cache_size: 2048,
            max_wildcard_expansion_size: 500,
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_legacy_constants() {
        let cfg = SymbolResolutionConfig::default();
        assert_eq!(cfg.max_reexport_chain_depth, 5);
        assert_eq!(cfg.max_scope_chain_depth, 100);
        assert_eq!(cfg.resolution_cache_size, 4096);
        assert_eq!(cfg.wildcard_cache_size, 4096);
        assert_eq!(cfg.linear_growth_warn_entries, 100_000);
        assert_eq!(cfg.max_wildcard_expansion_size, 1000);
        assert!(!cfg.disable_wildcard_expansion);
        cfg.validate_structured().expect("defaults must validate");
    }

    #[test]
    fn validate_rejects_zero_depth() {
        let mut cfg = SymbolResolutionConfig {
            max_reexport_chain_depth: 0,
            ..Default::default()
        };
        assert!(cfg.validate_structured().is_err());
        cfg = SymbolResolutionConfig {
            max_scope_chain_depth: 0,
            ..Default::default()
        };
        assert!(cfg.validate_structured().is_err());
        cfg = SymbolResolutionConfig {
            resolution_cache_size: 0,
            ..Default::default()
        };
        assert!(cfg.validate_structured().is_err());
        cfg = SymbolResolutionConfig {
            wildcard_cache_size: 0,
            ..Default::default()
        };
        assert!(cfg.validate_structured().is_err());
    }

    #[test]
    fn validate_rejects_zero_wildcard_when_enabled() {
        let mut cfg = SymbolResolutionConfig {
            max_wildcard_expansion_size: 0,
            ..Default::default()
        };
        assert!(cfg.validate_structured().is_err());
        cfg.disable_wildcard_expansion = true;
        cfg.validate_structured()
            .expect("zero size ok when disabled");
    }

    #[test]
    fn serde_roundtrip() {
        let cfg = SymbolResolutionConfig::default();
        let s = toml::to_string_pretty(&cfg).expect("serialize");
        let de: SymbolResolutionConfig = toml::from_str(&s).expect("deserialize");
        assert_eq!(de.max_reexport_chain_depth, cfg.max_reexport_chain_depth);
        assert_eq!(de.resolution_cache_size, cfg.resolution_cache_size);
        assert_eq!(de.wildcard_cache_size, cfg.wildcard_cache_size);
        assert_eq!(
            de.linear_growth_warn_entries,
            cfg.linear_growth_warn_entries
        );
    }
}
