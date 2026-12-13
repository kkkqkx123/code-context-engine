//! Persisted semantic facts and contract graph payloads.
//!
//! Facts are extractor output: storage keeps the serialized bytes and the
//! fact count only, and never interprets framework semantics. The resolved
//! contract graph is stored as graph-domain nodes and edges, so readers can
//! project it without touching the extractor model.

/// Semantic facts extracted from one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractFactRecord {
    /// Project-relative file path.
    pub file: String,
    /// Serialized extractor output; opaque to storage.
    pub facts_json: String,
    /// Number of facts in `facts_json`, for diagnostics and empty-set checks.
    pub fact_count: u32,
}

impl ContractFactRecord {
    /// Build a record from a serialized fact list.
    pub fn new(file: impl Into<String>, facts_json: impl Into<String>, fact_count: u32) -> Self {
        Self {
            file: file.into(),
            facts_json: facts_json.into(),
            fact_count,
        }
    }

    /// Whether the record carries no facts; such rows are deleted on write.
    pub fn is_empty(&self) -> bool {
        self.fact_count == 0
    }
}
