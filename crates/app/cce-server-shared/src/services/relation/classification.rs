//! Classification helpers.

use std::collections::HashMap;

use cce_orchestrator::query::RelationQueryOptions;
use cce_types::ExternalCallType;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClassificationCategory {
    Stdlib,
    External,
    Dev,
    Local,
    Unknown,
}

impl ClassificationCategory {
    /// Parse a classification label, case-insensitively.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.to_ascii_lowercase().as_str() {
            "stdlib" | "std" => Some(Self::Stdlib),
            "external" | "ext" | "third_party" => Some(Self::External),
            "dev" | "development" => Some(Self::Dev),
            "local" | "path" => Some(Self::Local),
            "unknown" | "other" => Some(Self::Unknown),
            _ => None,
        }
    }

    /// Canonical label of the category.
    pub fn label(self) -> &'static str {
        match self {
            Self::Stdlib => "stdlib",
            Self::External => "external",
            Self::Dev => "dev",
            Self::Local => "local",
            Self::Unknown => "unknown",
        }
    }

    pub(crate) fn into_probe(self) -> ExternalCallType {
        match self {
            Self::Stdlib => ExternalCallType::StandardLibrary {
                library: String::new(),
            },
            Self::External => ExternalCallType::ExternalLibrary {
                package: String::new(),
            },
            Self::Dev => ExternalCallType::DevDependency {
                package: String::new(),
            },
            Self::Local => ExternalCallType::LocalDependency {
                package: String::new(),
            },
            Self::Unknown => ExternalCallType::Unknown {
                raw_target: String::new(),
            },
        }
    }
}

/// Counts of resolved relations grouped by classification label.
#[derive(Debug, Clone)]
pub struct ClassificationStats {
    pub stats: HashMap<String, usize>,
    pub total: usize,
    pub relation_epoch: i64,
}

/// Traversal direction of a call-chain query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallDirection {
    /// Caller to callees.
    Forward,
    /// Callee to callers.
    Backward,
}

impl CallDirection {
    /// Parse the canonical wire labels `out` (callees) and `in` (callers),
    /// matching the graph direction vocabulary.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "out" => Some(Self::Forward),
            "in" => Some(Self::Backward),
            _ => None,
        }
    }

    /// Canonical wire label of the direction.
    pub fn label(self) -> &'static str {
        match self {
            Self::Forward => "out",
            Self::Backward => "in",
        }
    }

    /// Wire direction enum value corresponding to this direction.
    pub fn wire(self) -> cce_api::models::CallChainDirection {
        match self {
            Self::Forward => cce_api::models::CallChainDirection::Out,
            Self::Backward => cce_api::models::CallChainDirection::In,
        }
    }
}

/// Filter options for the call-semantics tools: only call-domain edges between
/// resolvable project entities qualify.
pub fn call_domain_options() -> RelationQueryOptions {
    RelationQueryOptions::new()
        .with_relation_domains(vec!["call".to_string()])
        .with_include_external(false)
}
