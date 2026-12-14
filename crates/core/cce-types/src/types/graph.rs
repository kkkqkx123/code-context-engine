//! Heterogeneous graph domain types.
//!
//! The graph is the canonical storage shape for both code symbols and system
//! contracts (routes, DTOs, tables, mapper statements, message channels).
//! Symbol relations produced by the existing resolver project into this model;
//! contract facts from `cce-contract` resolve into the same node and edge set.
//!
//! Identity rules:
//! - `NodeId` is a namespaced canonical key, never a parse-order ordinal.
//! - `stable_id` survives rebuilds, file moves and epoch changes.
//! - Edge kinds are open strings with a validated domain prefix; unknown
//!   plugin kinds must never be coerced into a call edge.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use super::Span;
use super::entity::{Entity, EntityKind};
use super::relation::{RelationType, ResolvedRelation};

/// Schema version for serialized graph payloads.
pub const GRAPH_SCHEMA_VERSION: u32 = 1;

/// Schema version for persisted contract graph payloads.
///
/// Bump it whenever a persisted node, edge or unresolved entry changes shape,
/// so readers can reject payloads they cannot interpret instead of silently
/// projecting a partial graph.
pub const CONTRACT_GRAPH_SCHEMA_VERSION: u32 = 1;

/// Namespaced node identity.
///
/// The string form is `namespace:key`, for example `http:GET:/order/{id}`,
/// `table:order_item` or `sym:backend/src/main/java/com/foo/OrderService.java::save`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NodeId(pub String);

impl NodeId {
    /// Build an id from a namespace and key, rejecting empty or malformed input.
    pub fn new(namespace: &str, key: &str) -> Result<Self, GraphModelError> {
        let namespace = namespace.trim();
        let key = key.trim();
        if namespace.is_empty() {
            return Err(GraphModelError::EmptyNamespace);
        }
        if key.is_empty() {
            return Err(GraphModelError::EmptyKey);
        }
        if key.contains('\n') || key.contains('\r') {
            return Err(GraphModelError::InvalidKey(key.to_string()));
        }
        if !namespace
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        {
            return Err(GraphModelError::InvalidNamespace(namespace.to_string()));
        }
        Ok(Self(format!("{namespace}:{key}")))
    }

    /// Parse an existing canonical id.
    pub fn parse(raw: &str) -> Result<Self, GraphModelError> {
        let (namespace, key) = raw
            .split_once(':')
            .ok_or_else(|| GraphModelError::InvalidKey(raw.to_string()))?;
        Self::new(namespace, key)
    }

    /// Symbol node keyed by project-relative file and scoped name.
    pub fn symbol(file_path: &str, scoped_name: &str) -> Self {
        let path = crate::path::normalize_project_path(file_path);
        Self(format!("sym:{path}::{scoped_name}"))
    }

    /// File node keyed by the normalized project-relative path.
    pub fn file(file_path: &str) -> Self {
        let path = crate::path::normalize_project_path(file_path);
        Self(format!("file:{path}"))
    }

    /// Backend endpoint keyed by verb and normalized path.
    pub fn http(method: &str, path: &str) -> Self {
        let method = method.trim().to_ascii_uppercase();
        let path = normalize_route_path(path);
        Self(format!("http:{method}:{path}"))
    }

    /// Physical table or view node.
    pub fn table(name: &str) -> Self {
        Self(format!("table:{}", name.trim().to_ascii_lowercase()))
    }

    /// Contract type node.
    pub fn dto(qualified_name: &str) -> Self {
        Self(format!("dto:{}", qualified_name.trim()))
    }

    /// Message channel keyed by topic and optional tag.
    pub fn event(topic: &str, tag: Option<&str>) -> Self {
        match tag.filter(|t| !t.is_empty()) {
            Some(tag) => Self(format!("event:{}:{tag}", topic.trim())),
            None => Self(format!("event:{}", topic.trim())),
        }
    }

    /// Cache key after channel normalization.
    pub fn cache(key: &str) -> Self {
        Self(format!("cache:{}", key.trim()))
    }

    /// Namespace segment before the first colon.
    pub fn namespace(&self) -> &str {
        self.0.split_once(':').map(|(ns, _)| ns).unwrap_or("")
    }

    /// Key segment after the first colon.
    pub fn key(&self) -> &str {
        self.0.split_once(':').map(|(_, key)| key).unwrap_or("")
    }

    /// Borrow the canonical string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::str::FromStr for NodeId {
    type Err = GraphModelError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        Self::parse(raw)
    }
}

fn normalize_route_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len() + 1);
    if !path.starts_with('/') {
        out.push('/');
    }
    for ch in path.trim().chars() {
        if ch == '\\' {
            out.push('/');
        } else {
            out.push(ch);
        }
    }
    while out.len() > 1 && out.ends_with('/') {
        out.pop();
    }
    out
}

/// Node kind. Open by design so plugins and framework extractors can add
/// domains without changing a closed enum.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NodeKind(pub String);

impl NodeKind {
    pub const SYMBOL: &'static str = "symbol";
    pub const FILE: &'static str = "file";
    pub const HTTP_ENDPOINT: &'static str = "http_endpoint";
    pub const DTO: &'static str = "dto";
    pub const TABLE: &'static str = "table";
    pub const COLUMN: &'static str = "column";
    pub const MAPPER: &'static str = "mapper";
    pub const SQL_STATEMENT: &'static str = "sql_statement";
    pub const EVENT: &'static str = "event";
    pub const CACHE_KEY: &'static str = "cache_key";
    pub const LOCK_KEY: &'static str = "lock_key";
    pub const PERMISSION: &'static str = "permission";
    pub const CONFIG_KEY: &'static str = "config_key";

    pub fn new(kind: &str) -> Result<Self, GraphModelError> {
        let kind = kind.trim();
        if kind.is_empty() {
            return Err(GraphModelError::EmptyKind);
        }
        if !kind
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        {
            return Err(GraphModelError::InvalidKind(kind.to_string()));
        }
        Ok(Self(kind.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for NodeKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Edge kind with a validated dot-separated domain prefix.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EdgeKind(pub String);

impl EdgeKind {
    /// Call and structural relations carried over from the symbol resolver.
    pub const CALL_DIRECT: &'static str = "call.direct";
    pub const INHERITANCE: &'static str = "struct.inheritance";
    pub const IMPLEMENTATION: &'static str = "struct.implementation";
    pub const STRUCT_DECLARES: &'static str = "struct.declares";
    /// HTTP contract edges.
    pub const HTTP_CALLS: &'static str = "http.calls";
    pub const HTTP_HANDLED_BY: &'static str = "http.handled_by";
    pub const DTO_RETURNS: &'static str = "dto.returns";
    pub const DTO_ACCEPTS: &'static str = "dto.accepts";
    pub const DTO_HAS_FIELD: &'static str = "dto.has_field";
    pub const DTO_EXTENDS: &'static str = "dto.extends";
    /// SQL contract edges.
    pub const SQL_BINDS_XML: &'static str = "sql.binds_xml";
    pub const SQL_MANAGES_ENTITY: &'static str = "sql.manages_entity";
    pub const SQL_ACCEPTS: &'static str = "sql.accepts";
    pub const SQL_RETURNS: &'static str = "sql.returns";
    pub const SQL_READS_TABLE: &'static str = "sql.reads_table";
    pub const SQL_WRITES_TABLE: &'static str = "sql.writes_table";
    pub const SQL_LOCKS_TABLE: &'static str = "sql.locks_table";
    pub const SQL_INCLUDES: &'static str = "sql.includes";
    /// Message and cache edges.
    pub const MQ_PUBLISHES: &'static str = "mq.publishes";
    pub const MQ_CONSUMES: &'static str = "mq.consumes";
    pub const CACHE_CACHES: &'static str = "cache.caches";
    pub const CACHE_EVICTS: &'static str = "cache.evicts";
    /// Aspect edges.
    pub const AOP_ADVISES: &'static str = "aop.advises";
    /// Front-end binding edges.
    pub const UI_USES_FIELD: &'static str = "ui.uses_field";

    const KNOWN_DOMAINS: &'static [&'static str] = &[
        "call", "struct", "http", "dto", "sql", "mq", "cache", "lock", "perm", "aop", "ui",
    ];

    pub fn new(kind: &str) -> Result<Self, GraphModelError> {
        let kind = kind.trim();
        if kind.is_empty() {
            return Err(GraphModelError::EmptyKind);
        }
        let (domain, rest) = kind
            .split_once('.')
            .ok_or_else(|| GraphModelError::InvalidEdgeKind(kind.to_string()))?;
        if rest.is_empty()
            || !domain.chars().all(|c| c.is_ascii_lowercase() || c == '_')
            || !rest
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '.')
        {
            return Err(GraphModelError::InvalidEdgeKind(kind.to_string()));
        }
        Ok(Self(kind.to_string()))
    }

    /// Whether the domain is one the host understands.
    pub fn is_known_domain(&self) -> bool {
        Self::KNOWN_DOMAINS.contains(&self.domain())
    }

    pub fn domain(&self) -> &str {
        self.0
            .split_once('.')
            .map(|(domain, _)| domain)
            .unwrap_or("")
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for EdgeKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Extraction confidence. Rules and gates must branch on this, not on names.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    /// Depends on naming or path conventions.
    Heuristic,
    /// Derived by a deterministic cross-file rule.
    Inferred,
    /// Directly decidable from syntax.
    #[default]
    Extracted,
}

impl Confidence {
    pub fn rank(self) -> u8 {
        match self {
            Self::Heuristic => 0,
            Self::Inferred => 1,
            Self::Extracted => 2,
        }
    }
}

/// Where a node or edge came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Evidence {
    /// Project-relative file path.
    pub file: String,
    /// Symbol or SQL statement the evidence points at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    /// Source span of the evidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<Span>,
    /// Free-form detail (gateway chain, resolver rule, rewrite hop).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl Evidence {
    pub fn file(file: impl Into<String>) -> Self {
        Self {
            file: file.into(),
            ..Default::default()
        }
    }

    pub fn with_symbol(mut self, symbol: impl Into<String>) -> Self {
        self.symbol = Some(symbol.into());
        self
    }

    pub fn with_span(mut self, span: Span) -> Self {
        self.span = Some(span);
        self
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }
}

/// Graph node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphNode {
    pub id: NodeId,
    /// Cross-epoch identity used by findings and acknowledgements.
    pub stable_id: String,
    pub kind: NodeKind,
    /// Language or framework subtype (for symbols this carries `EntityKind`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtype: Option<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<Span>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<NodeId>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attrs: BTreeMap<String, String>,
}

impl GraphNode {
    pub fn new(id: NodeId, kind: NodeKind, name: impl Into<String>) -> Self {
        let stable_id = id.0.clone();
        Self {
            id,
            stable_id,
            kind,
            subtype: None,
            name: name.into(),
            file: None,
            span: None,
            parent: None,
            attrs: BTreeMap::new(),
        }
    }

    pub fn with_stable_id(mut self, stable_id: impl Into<String>) -> Self {
        self.stable_id = stable_id.into();
        self
    }

    pub fn with_file(mut self, file: impl Into<String>) -> Self {
        self.file = Some(file.into());
        self
    }

    pub fn with_span(mut self, span: Span) -> Self {
        self.span = Some(span);
        self
    }

    pub fn with_subtype(mut self, subtype: impl Into<String>) -> Self {
        self.subtype = Some(subtype.into());
        self
    }

    pub fn with_parent(mut self, parent: NodeId) -> Self {
        self.parent = Some(parent);
        self
    }

    pub fn with_attr(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.attrs.insert(key.into(), value.into());
        self
    }

    /// Project a parser entity into a symbol node.
    ///
    /// `scoped_name` is supplied by the caller because file-local `EntityId`
    /// values cannot be turned into a cross-run identity on their own.
    pub fn from_entity(
        file_path: &str,
        scoped_name: &str,
        entity: &Entity,
        stable_id: impl Into<String>,
    ) -> Self {
        let id = NodeId::symbol(file_path, scoped_name);
        let mut attrs: BTreeMap<String, String> = entity
            .metadata
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        for (key, value) in &entity.attributes {
            attrs.entry(key.clone()).or_insert_with(|| value.clone());
        }
        if !entity.signature.is_empty() {
            attrs.insert("signature".to_string(), entity.signature.clone());
        }
        if let Some(return_type) = &entity.return_type {
            attrs.insert("return_type".to_string(), return_type.clone());
        }
        if entity.is_stdlib {
            attrs.insert("stdlib".to_string(), "true".to_string());
        }
        Self {
            id,
            stable_id: stable_id.into(),
            kind: NodeKind(NodeKind::SYMBOL.to_string()),
            subtype: Some(entity_kind_label(entity.kind, entity.subtype.as_deref())),
            name: entity.name.clone(),
            file: Some(file_path.to_string()),
            span: Some(entity.span),
            parent: None,
            attrs,
        }
    }
}

fn entity_kind_label(kind: EntityKind, subtype: Option<&str>) -> String {
    match subtype.filter(|value| !value.is_empty()) {
        Some(subtype) => format!("{kind}.{subtype}"),
        None => kind.to_string(),
    }
}

/// Graph edge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphEdge {
    pub from: NodeId,
    pub to: NodeId,
    pub kind: EdgeKind,
    pub confidence: Confidence,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<Evidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<Span>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attrs: BTreeMap<String, String>,
}

impl GraphEdge {
    pub fn new(from: NodeId, to: NodeId, kind: EdgeKind, confidence: Confidence) -> Self {
        Self {
            from,
            to,
            kind,
            confidence,
            evidence: Vec::new(),
            span: None,
            attrs: BTreeMap::new(),
        }
    }

    pub fn with_evidence(mut self, evidence: Evidence) -> Self {
        self.evidence.push(evidence);
        self
    }

    pub fn with_span(mut self, span: Span) -> Self {
        self.span = Some(span);
        self
    }

    pub fn with_attr(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.attrs.insert(key.into(), value.into());
        self
    }

    /// Project a resolved symbol relation into a graph edge.
    pub fn from_relation(
        from: NodeId,
        to: NodeId,
        relation: &ResolvedRelation,
        file_path: &str,
    ) -> Result<Self, GraphModelError> {
        let kind = EdgeKind::new(&relation_kind(&relation.relation_type))?;
        let mut evidence = Evidence::file(file_path).with_span(relation.span);
        if !relation.callee_name.is_empty() {
            evidence = evidence.with_symbol(relation.callee_name.clone());
        }
        let mut edge = Self::new(from, to, kind, Confidence::Extracted)
            .with_evidence(evidence)
            .with_span(relation.span);
        if let Some(owner_type) = &relation.owner_type {
            edge = edge.with_attr("owner_type", owner_type.clone());
        }
        if let Some(signature) = &relation.overload_signature {
            edge = edge.with_attr("overload_signature", signature.clone());
        }
        Ok(edge)
    }
}

fn relation_kind(relation_type: &RelationType) -> String {
    match relation_type {
        RelationType::DirectCall => EdgeKind::CALL_DIRECT.to_string(),
        RelationType::Inheritance => EdgeKind::INHERITANCE.to_string(),
        RelationType::Implementation => EdgeKind::IMPLEMENTATION.to_string(),
        other => format!("call.{}", sanitize_kind_segment(&other.to_string())),
    }
}

fn sanitize_kind_segment(raw: &str) -> String {
    raw.chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect()
}

/// A reference the contract resolver could not bind.
///
/// Unresolved entries are blind spots, not absences: analysis surfaces them so
/// a missing binding is never reported as "no impact".
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
pub struct UnresolvedReference {
    /// Subject of the failed binding (route, statement, field, ...).
    pub subject: String,
    /// Edge kind the resolver tried to emit.
    pub kind: String,
    /// Why the binding failed; stable enough for grouping.
    pub reason: String,
    /// Project-relative file the reference was recorded in.
    #[serde(default)]
    pub file: String,
}

/// Persisted form of a resolved contract graph.
///
/// This is the only contract payload storage handles: it carries graph-domain
/// types and never the extractor's fact model, so no backend has to interpret
/// framework semantics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ContractGraphSnapshot {
    /// Payload schema version, checked by readers before projection.
    #[serde(default)]
    pub schema_version: u32,
    /// Nodes sorted by canonical id.
    #[serde(default)]
    pub nodes: Vec<GraphNode>,
    /// Edges sorted by source, kind and target.
    #[serde(default)]
    pub edges: Vec<GraphEdge>,
    /// Blind spots sorted by file, kind and subject.
    #[serde(default)]
    pub unresolved: Vec<UnresolvedReference>,
}

impl ContractGraphSnapshot {
    /// Whether the payload is empty (no nodes, edges or blind spots).
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty() && self.edges.is_empty() && self.unresolved.is_empty()
    }
}

/// Errors raised while constructing graph identities or kinds.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GraphModelError {
    #[error("node namespace must not be empty")]
    EmptyNamespace,
    #[error("node key must not be empty")]
    EmptyKey,
    #[error("node namespace contains invalid characters: {0}")]
    InvalidNamespace(String),
    #[error("node key contains invalid characters: {0}")]
    InvalidKey(String),
    #[error("graph kind must not be empty")]
    EmptyKind,
    #[error("graph kind contains invalid characters: {0}")]
    InvalidKind(String),
    #[error("edge kind must be domain-prefixed and lowercase: {0}")]
    InvalidEdgeKind(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::entity::{Entity, EntityId, EntityKind};
    use crate::types::relation::RelationType;

    #[test]
    fn node_ids_are_namespaced_and_normalized() {
        let endpoint = NodeId::http("get", "order/{id}/");
        assert_eq!(endpoint.as_str(), "http:GET:/order/{id}");
        assert_eq!(endpoint.namespace(), "http");

        let table = NodeId::table("Order_Item");
        assert_eq!(table.as_str(), "table:order_item");

        let symbol = NodeId::symbol("./backend/../backend/src/A.java", "A::run");
        assert_eq!(symbol.namespace(), "sym");
        assert!(symbol.as_str().contains("A::run"));
    }

    #[test]
    fn node_id_rejects_malformed_input() {
        assert!(NodeId::new("", "key").is_err());
        assert!(NodeId::new("HTTP", "key").is_err());
        assert!(NodeId::new("http", "").is_err());
        assert!(NodeId::parse("missing-separator").is_err());
    }

    #[test]
    fn edge_kinds_require_domains() {
        let kind = EdgeKind::new("sql.writes_table").expect("valid kind");
        assert_eq!(kind.domain(), "sql");
        assert!(kind.is_known_domain());
        assert!(EdgeKind::new("writes_table").is_err());
        assert!(EdgeKind::new("SQL.writes").is_err());
        assert!(EdgeKind::new("sql.").is_err());

        let plugin = EdgeKind::new("plugin.custom_edge").expect("plugin kinds stay open");
        assert!(!plugin.is_known_domain());
    }

    #[test]
    fn confidence_orders_from_heuristic_to_extracted() {
        assert!(Confidence::Extracted > Confidence::Inferred);
        assert!(Confidence::Inferred > Confidence::Heuristic);
    }

    #[test]
    fn entity_projects_to_symbol_node() {
        let mut entity = Entity::new(
            EntityId(7),
            EntityKind::Method,
            "save".to_string(),
            Span::default(),
        );
        entity.signature = "save(Order)".to_string();
        entity
            .metadata
            .insert("annotation".to_string(), "@Transactional".to_string());
        let node = GraphNode::from_entity("src/A.java", "A::save", &entity, "sym_abc");
        assert_eq!(node.kind.as_str(), NodeKind::SYMBOL);
        assert_eq!(node.subtype.as_deref(), Some("method"));
        assert_eq!(node.stable_id, "sym_abc");
        assert_eq!(
            node.attrs.get("signature").map(String::as_str),
            Some("save(Order)")
        );
        assert_eq!(
            node.attrs.get("annotation").map(String::as_str),
            Some("@Transactional")
        );
    }

    #[test]
    fn resolved_relation_projects_to_typed_edge() {
        let relation = ResolvedRelation {
            caller: EntityId(1),
            callee_id: Some(EntityId(2)),
            callee_name: "OrderService::save".to_string(),
            relation_type: RelationType::DirectCall,
            span: Span::default(),
            is_external: false,
            external_type: None,
            callee_symbol: None,
            stdlib_category: None,
            owner_type: Some("OrderService".to_string()),
            call_context: Default::default(),
            overload_signature: None,
            call_frequency: 1,
            cfg_condition: None,
        };
        let edge = GraphEdge::from_relation(
            NodeId::symbol("src/A.java", "A::run"),
            NodeId::symbol("src/B.java", "B::save"),
            &relation,
            "src/A.java",
        )
        .expect("edge");
        assert_eq!(edge.kind.as_str(), EdgeKind::CALL_DIRECT);
        assert_eq!(edge.confidence, Confidence::Extracted);
        assert_eq!(edge.evidence.len(), 1);
        assert_eq!(edge.evidence[0].file, "src/A.java");
        assert_eq!(
            edge.attrs.get("owner_type").map(String::as_str),
            Some("OrderService")
        );
    }
}
