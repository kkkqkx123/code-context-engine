//! Semantic fact model.
//!
//! Facts are file-scoped, immutable and cacheable. They carry no cross-file
//! conclusion: route tables, DTO closures, XML include expansion and gateway
//! rewrites are computed by the project resolver from these facts.

use cce_types::{Confidence, Span};
use serde::{Deserialize, Serialize};

/// Version of the fact schema and extractor semantics.
///
/// Bumping this value invalidates cached facts even when file contents are
/// unchanged, so extractor fixes always take effect.
pub const SEMANTIC_FACT_VERSION: u32 = 1;

/// Default upper bound per file. Extraction stops cleanly instead of growing
/// without bound on generated files.
pub const DEFAULT_MAX_FACTS_PER_FILE: usize = 20_000;

/// Fact category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FactKind {
    Route,
    Type,
    Field,
    Mapper,
    SqlStatement,
    TableRef,
    Channel,
    HttpCall,
    UiField,
    Config,
}

/// A single file-scoped semantic fact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemanticFact {
    /// Deterministic, content-independent identity within the file scope.
    pub id: String,
    pub kind: FactKind,
    pub file: String,
    pub span: Span,
    pub confidence: Confidence,
    pub payload: FactPayload,
}

impl SemanticFact {
    pub fn new(
        id: impl Into<String>,
        kind: FactKind,
        file: impl Into<String>,
        span: Span,
        confidence: Confidence,
        payload: FactPayload,
    ) -> Self {
        Self {
            id: id.into(),
            kind,
            file: file.into(),
            span,
            confidence,
            payload,
        }
    }
}

/// Typed fact payload. Serialized with an explicit `type` tag so stored facts
/// stay readable across extractor versions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum FactPayload {
    Route(RouteFact),
    Type(TypeFact),
    Field(FieldFact),
    Mapper(MapperFact),
    SqlStatement(SqlStatementFact),
    TableRef(TableRefFact),
    Channel(ChannelFact),
    HttpCall(HttpCallFact),
    UiField(UiFieldFact),
    Config(ConfigFact),
}

/// Spring MVC route contribution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RouteFact {
    /// Class that owns the handler.
    pub owner: String,
    /// Handler method, empty for class-level contributions.
    pub method: String,
    /// Whether this fact comes from the type declaration.
    pub class_level: bool,
    /// HTTP verbs declared on the annotation.
    pub http_methods: Vec<String>,
    /// Declared path values, before context-path and class prefix join.
    pub paths: Vec<String>,
    /// Annotation simple names that produced this route.
    pub annotations: Vec<String>,
    /// Configured servlet context path, joined by the project resolver.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_path: Option<String>,
    /// Request body type declared by the handler signature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_type: Option<String>,
    /// Return type declared by the handler signature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_type: Option<String>,
}

/// Type or type-parameter declaration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TypeFact {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qualified_name: Option<String>,
    /// `class`, `interface`, `record`, `enum` or `annotation`.
    pub type_kind: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub super_types: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub generic_args: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub annotations: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table_name: Option<String>,
}

/// Field declaration, including DTO fields and entity columns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct FieldFact {
    pub owner: String,
    pub name: String,
    pub type_name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub generic_args: Vec<String>,
    pub required: bool,
    pub persistent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serialized_name: Option<String>,
}

/// Mapper XML declaration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MapperFact {
    pub namespace: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub result_map_types: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sql_fragments: Vec<String>,
}

/// SQL statement inside a mapper XML.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SqlStatementFact {
    pub namespace: String,
    pub id: String,
    /// `select`, `insert`, `update` or `delete`.
    pub operation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameter_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_map: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub include_refs: Vec<String>,
}

/// Table referenced by a SQL statement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TableRefFact {
    pub namespace: String,
    pub statement_id: String,
    pub table: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qualified_table: Option<String>,
    /// `read`, `write` or `lock`.
    pub access: String,
}

/// Implicit channel: event, MQ, cache, lock, permission or aspect.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ChannelFact {
    /// `event`, `mq`, `cache`, `lock`, `perm` or `aop`.
    pub channel_kind: String,
    pub key: String,
    pub owner: String,
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Frontend HTTP call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct HttpCallFact {
    pub caller: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_type: Option<String>,
}

/// Field access found in a Vue/JSX template.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct UiFieldFact {
    pub owner: String,
    /// Dotted field path, for example `form.status`.
    pub path: String,
    /// `v_model`, `binding`, `table_column` or `interpolation`.
    pub source_kind: String,
}

/// Project configuration value that participates in contract resolution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ConfigFact {
    pub key: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// Extraction configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemanticConfig {
    pub max_facts_per_file: usize,
    pub context_path: Option<String>,
    pub table_prefixes: Vec<String>,
}

impl Default for SemanticConfig {
    fn default() -> Self {
        Self {
            max_facts_per_file: DEFAULT_MAX_FACTS_PER_FILE,
            context_path: None,
            table_prefixes: Vec::new(),
        }
    }
}

/// Bounded fact accumulator with deterministic ordering.
#[derive(Debug)]
pub struct FactBatch {
    file: String,
    cap: usize,
    facts: Vec<SemanticFact>,
    truncated: bool,
}

impl FactBatch {
    pub fn new(file: impl Into<String>, cap: usize) -> Self {
        Self {
            file: file.into(),
            cap,
            facts: Vec::new(),
            truncated: false,
        }
    }

    pub fn push(&mut self, fact: SemanticFact) {
        if self.facts.len() >= self.cap {
            self.truncated = true;
            return;
        }
        self.facts.push(fact);
    }

    /// Finish extraction: stable de-duplication by id, then span/kind ordering.
    ///
    /// Reaching the cap is reported instead of silently truncating, so a file
    /// that produced too many facts stays visible in the build log.
    pub fn finish(mut self) -> Vec<SemanticFact> {
        self.facts.sort_by(|left, right| {
            left.span
                .start_byte
                .cmp(&right.span.start_byte)
                .then_with(|| left.id.cmp(&right.id))
        });
        self.facts.dedup_by(|left, right| left.id == right.id);
        if self.truncated {
            tracing::warn!(
                file = %self.file,
                cap = self.cap,
                "semantic fact cap reached; remaining facts were dropped"
            );
        }
        self.facts
    }
}
