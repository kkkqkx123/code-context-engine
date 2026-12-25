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
use sha2::{Digest, Sha256};

use super::Span;
use super::entity::{Entity, EntityKind};
use super::relation::RelationGraphFilter;
use super::relation::{CallContext, RelationType, ResolvedRelation, StableSymbolKey, edge_load};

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
    ///
    /// Internal construction key only: this variable-length form must not
    /// appear as a published node id. Published symbol identity is the
    /// content digest produced by [`Self::stable_symbol`].
    pub fn symbol(file_path: &str, scoped_name: &str) -> Self {
        let path = crate::path::normalize_project_path(file_path);
        Self(format!("sym:{path}::{scoped_name}"))
    }

    /// Symbol node identified by the stable symbol digest (`sym_<sha256>`).
    ///
    /// The same source symbol produces this id in the symbol graph and in
    /// the contract graph, so both graphs join on one external identity.
    pub fn stable_symbol(key: &StableSymbolKey) -> Self {
        Self(key.stable_id().0)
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
    /// Node outside the indexed project (external callee or type).
    pub const EXTERNAL: &'static str = "external";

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

impl fmt::Display for Confidence {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Heuristic => "heuristic",
            Self::Inferred => "inferred",
            Self::Extracted => "extracted",
        })
    }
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
    /// Scoped symbol name from the symbol table, when the node is a symbol.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scoped_name: Option<String>,
    /// Formatted signature of the defining entity, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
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
            scoped_name: None,
            signature: None,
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

    pub fn with_scoped_name(mut self, scoped_name: impl Into<String>) -> Self {
        self.scoped_name = Some(scoped_name.into());
        self
    }

    pub fn with_signature(mut self, signature: impl Into<String>) -> Self {
        self.signature = Some(signature.into());
        self
    }

    /// Project a parser entity into a symbol node.
    ///
    /// `scoped_name` is supplied by the caller because file-local `EntityId`
    /// values cannot be turned into a cross-run identity on their own. The
    /// node id and stable id are the digest of `key`, so the projection
    /// joins the symbol graph and the contract graph on one identity.
    pub fn from_entity(
        file_path: &str,
        scoped_name: &str,
        entity: &Entity,
        key: &StableSymbolKey,
    ) -> Self {
        let id = NodeId::stable_symbol(key);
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
            id: id.clone(),
            stable_id: id.0,
            kind: NodeKind(NodeKind::SYMBOL.to_string()),
            subtype: Some(entity_kind_label(entity.kind, entity.subtype.as_deref())),
            name: entity.name.clone(),
            file: Some(crate::path::normalize_project_path(file_path)),
            span: Some(entity.span),
            parent: None,
            scoped_name: Some(scoped_name.to_string()),
            signature: (!entity.signature.is_empty()).then(|| entity.signature.clone()),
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
///
/// One edge shape serves contract edges and symbol relations alike:
/// `kind` carries the edge family, `relation_type` the exact symbol
/// relation when the edge came from resolution, and `confidence` only the
/// strength of the evidence. Whether the target lies outside the project
/// is carried separately by `is_external`, never by the confidence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphEdge {
    pub from: NodeId,
    pub to: NodeId,
    pub kind: EdgeKind,
    pub confidence: Confidence,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<Evidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<Span>,
    /// Exact symbol relation type, when projected from a resolved relation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relation_type: Option<RelationType>,
    /// How the call site invokes the target (`direct`, `instance_method`, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_context: Option<String>,
    /// True when the edge points outside the indexed project.
    #[serde(default)]
    pub is_external: bool,
    /// Structural bearing: relation strength scaled by call heat.
    #[serde(
        default = "default_edge_weight",
        skip_serializing_if = "is_default_edge_weight"
    )]
    pub weight: f32,
    /// Conditional-compilation guard the caller entity carries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cfg_condition: Option<String>,
    /// Call-site byte span (`start-end`) for call-class edges.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callsite: Option<String>,
    /// Stable edge identity over `(source, target, relation[, callsite])`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub edge_id: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attrs: BTreeMap<String, String>,
}

fn default_edge_weight() -> f32 {
    1.0
}

fn is_default_edge_weight(weight: &f32) -> bool {
    *weight == 1.0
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
            relation_type: None,
            call_context: None,
            is_external: false,
            weight: 1.0,
            cfg_condition: None,
            callsite: None,
            edge_id: String::new(),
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

    pub fn with_relation_type(mut self, relation_type: RelationType) -> Self {
        self.relation_type = Some(relation_type);
        self
    }

    pub fn with_call_context(mut self, call_context: impl Into<String>) -> Self {
        self.call_context = Some(call_context.into());
        self
    }

    pub fn with_external(mut self, is_external: bool) -> Self {
        self.is_external = is_external;
        self
    }

    pub fn with_weight(mut self, weight: f32) -> Self {
        self.weight = weight;
        self
    }

    pub fn with_cfg_condition(mut self, cfg_condition: impl Into<String>) -> Self {
        self.cfg_condition = Some(cfg_condition.into());
        self
    }

    pub fn with_callsite(mut self, callsite: impl Into<String>) -> Self {
        self.callsite = Some(callsite.into());
        self
    }

    pub fn with_edge_id(mut self, edge_id: impl Into<String>) -> Self {
        self.edge_id = edge_id.into();
        self
    }

    /// Wire relation label: the exact relation type when projected from a
    /// resolved relation, otherwise the edge kind.
    pub fn query_relation(&self) -> String {
        match self.relation_type {
            Some(relation_type) => relation_type.to_string(),
            None => self.kind.as_str().to_string(),
        }
    }

    /// Coarse domain label for filter and display vocabularies.
    pub fn query_domain(&self) -> String {
        match self.relation_type {
            Some(relation_type) => relation_type.domain().to_string(),
            None => self.kind.domain().to_string(),
        }
    }

    /// Project a resolved symbol relation into a graph edge.
    ///
    /// Confidence reflects only the resolution evidence: a direct call is
    /// extracted, every other relation is inferred. Externality is carried
    /// by `is_external`, so an external direct call keeps extracted
    /// confidence and is marked external instead.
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
        let callsite = relation
            .relation_type
            .is_call()
            .then(|| callsite_of(&relation.span));
        let identity = edge_id_with_callsite(
            from.as_str(),
            to.as_str(),
            &relation.relation_type.to_string(),
            callsite.as_deref(),
        );
        let mut edge = Self::new(
            from,
            to,
            kind,
            evidence_confidence(&relation.relation_type, &relation.call_context),
        )
        .with_evidence(evidence)
        .with_span(relation.span)
        .with_relation_type(relation.relation_type)
        .with_call_context(relation.call_context.tag().to_string())
        .with_external(relation.is_external)
        .with_weight(edge_load(&relation.relation_type, relation.call_frequency))
        .with_edge_id(identity);
        if let Some(cfg_condition) = &relation.cfg_condition {
            edge = edge.with_cfg_condition(cfg_condition.clone());
        }
        if let Some(callsite) = callsite {
            edge = edge.with_callsite(callsite);
        }
        if let Some(owner_type) = &relation.owner_type {
            edge = edge.with_attr("owner_type", owner_type.clone());
        }
        if let Some(signature) = &relation.overload_signature {
            edge = edge.with_attr("overload_signature", signature.clone());
        }
        Ok(edge)
    }

    /// Project one traversal step into a graph edge.
    ///
    /// A path node records the traversal step, not a per-site tally, so the
    /// heat factor stays neutral; the bearing is the relation type's own.
    pub fn from_step(
        from: NodeId,
        to: NodeId,
        relation_type: RelationType,
        call_context: &CallContext,
    ) -> Result<Self, GraphModelError> {
        let kind = EdgeKind::new(&relation_kind(&relation_type))?;
        let identity = edge_id(from.as_str(), to.as_str(), &relation_type.to_string());
        Ok(Self::new(
            from,
            to,
            kind,
            evidence_confidence(&relation_type, call_context),
        )
        .with_relation_type(relation_type)
        .with_call_context(call_context.tag().to_string())
        .with_weight(edge_load(&relation_type, 0))
        .with_edge_id(identity))
    }
}

/// Evidence strength of one resolved relation, ignoring project externality.
pub fn evidence_confidence(relation_type: &RelationType, call_context: &CallContext) -> Confidence {
    if relation_type.is_call() && matches!(call_context, CallContext::Direct) {
        Confidence::Extracted
    } else {
        Confidence::Inferred
    }
}

/// Content-addressed identity of a graph edge.
///
/// Hashes the `(source, target, relation)` triple with the same digest shape
/// as node ids, so edge and node ids share one encoding convention.
pub fn edge_id(source: &str, target: &str, relation: &str) -> String {
    edge_id_with_callsite(source, target, relation, None)
}

/// Content-addressed identity with an optional call-site discriminator.
///
/// Call-class edges pass their `start-end` span so each call site is a
/// distinct edge; non-call edges pass `None` and collapse to the triple.
pub fn edge_id_with_callsite(
    source: &str,
    target: &str,
    relation: &str,
    callsite: Option<&str>,
) -> String {
    let mut hasher = Sha256::new();
    for component in [source, target, relation] {
        hasher.update((component.len() as u64).to_le_bytes());
        hasher.update(component.as_bytes());
    }
    if let Some(site) = callsite {
        hasher.update((site.len() as u64).to_le_bytes());
        hasher.update(site.as_bytes());
    }
    format!("edge_{:x}", hasher.finalize())
}

/// Render a call-site span for edge identity and display.
pub fn callsite_of(span: &Span) -> String {
    format!("{}-{}", span.start_byte, span.end_byte)
}

/// Render an entity kind with its serialized name.
pub fn kind_label(kind: &EntityKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_else(|| "unknown".to_string())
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

/// Relation filter for graph queries: the single decision shared by
/// traversal and materialization. See [`RelationGraphFilter`].
pub type GraphFilter = RelationGraphFilter;

/// A materialized subgraph: nodes plus induced edges.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SubGraph {
    /// Nodes in encounter order, deduplicated by id.
    pub nodes: Vec<GraphNode>,
    /// Edges whose endpoints are both present.
    pub edges: Vec<GraphEdge>,
}

impl SubGraph {
    /// Serialize the subgraph to node-link JSON bytes.
    pub fn to_node_link_json(&self) -> serde_json::Result<Vec<u8>> {
        serde_json::to_vec(&serde_json::json!({
            "nodes": self.nodes,
            "links": self.edges,
        }))
    }
}

/// Pagination over a materialized subgraph.
///
/// Addresses nodes only: the resulting edges are every edge induced on the
/// selected node page.
#[derive(Debug, Clone, Copy)]
pub struct GraphPagination {
    /// Number of leading nodes to skip.
    pub offset: usize,
    /// Maximum number of nodes to keep.
    pub limit: usize,
}

impl Default for GraphPagination {
    fn default() -> Self {
        Self {
            offset: 0,
            limit: usize::MAX,
        }
    }
}

/// A subgraph slice with totals before pagination.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PagedSubGraph {
    /// Nodes after pagination.
    pub nodes: Vec<GraphNode>,
    /// Every filtered edge whose endpoints are both present in `nodes`.
    pub edges: Vec<GraphEdge>,
    /// Node count before pagination.
    pub total_nodes: usize,
    /// Filtered edge count before pagination, over the whole node set.
    pub total_edges: usize,
}

impl PagedSubGraph {
    /// Drop pagination metadata, keeping only the materialized slice.
    pub fn into_subgraph(self) -> SubGraph {
        SubGraph {
            nodes: self.nodes,
            edges: self.edges,
        }
    }
}

/// A page of connected components with the total before pagination.
///
/// Components are ordered largest first so a truncated page keeps the
/// structurally significant ones; members are stable symbol ids sorted
/// within each component.
#[derive(Debug, Clone, Default)]
pub struct PagedComponents {
    /// Components after pagination, members as stable symbol ids.
    pub components: Vec<Vec<String>>,
    /// Component count before pagination.
    pub total_components: usize,
}

/// Tuning knobs for community detection.
///
/// Resolution controls granularity: larger values yield more and smaller
/// communities. Hub percentile enables hub governance: nodes above that
/// degree percentile are held out and reattached by majority vote.
/// Inferred scale down-weights deduced links so they cannot glue unrelated
/// clusters; the split knobs keep huge or incoherent groups readable.
#[derive(Debug, Clone, Copy)]
pub struct GraphCommunityOptions {
    /// Modularity resolution, finite and positive.
    pub resolution: f64,
    /// Optional hub-exclusion percentile in `0.0..100.0`.
    pub hub_percentile: Option<f64>,
    /// Weight multiplier for inferred links in `0.0..=1.0`.
    pub inferred_scale: f32,
    /// Communities larger than this fraction of the graph are split.
    pub max_community_fraction: f64,
    /// Cohesion below this threshold triggers the second split pass.
    pub cohesion_threshold: f64,
}

impl Default for GraphCommunityOptions {
    fn default() -> Self {
        Self {
            resolution: 1.0,
            hub_percentile: None,
            inferred_scale: 0.5,
            max_community_fraction: 0.25,
            cohesion_threshold: 0.05,
        }
    }
}

impl GraphCommunityOptions {
    /// Sanitized inferred-link multiplier in `0.0..=1.0`.
    pub fn sanitized_inferred_scale(&self) -> f32 {
        if self.inferred_scale.is_finite() && self.inferred_scale >= 0.0 {
            self.inferred_scale.min(1.0)
        } else {
            0.5
        }
    }

    /// Weight multiplier for one edge.
    ///
    /// Weak evidence (inferred or heuristic) counts at the inferred scale;
    /// extracted evidence counts fully. Externality is a separate axis:
    /// an external edge is attenuated to at most the inferred scale even
    /// when its evidence is extracted.
    pub fn confidence_scale(&self, confidence: Confidence, is_external: bool) -> f32 {
        let scale = self.sanitized_inferred_scale();
        let by_evidence = match confidence {
            Confidence::Extracted => 1.0,
            Confidence::Inferred | Confidence::Heuristic => scale,
        };
        if is_external {
            by_evidence.min(scale)
        } else {
            by_evidence
        }
    }
}

/// One community with explanatory metadata.
#[derive(Debug, Clone, Default)]
pub struct DetailedCommunity {
    /// Members as stable symbol ids in ascending order.
    pub members: Vec<String>,
    /// Intra-community edge density in `0.0..=1.0`.
    pub cohesion: f64,
    /// Highest weighted-degree member stable id, when the group is non-empty.
    pub hub: Option<String>,
}

/// A page of detailed communities with the total before pagination.
#[derive(Debug, Clone, Default)]
pub struct PagedDetailedCommunities {
    /// Communities after pagination.
    pub communities: Vec<DetailedCommunity>,
    /// Community count before pagination.
    pub total_communities: usize,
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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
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

        let key = crate::types::relation::StableSymbolKey::synthetic(
            "./backend/src/A.java",
            "A::run",
            EntityKind::Method,
        );
        let stable = NodeId::stable_symbol(&key);
        assert_eq!(stable.as_str(), key.stable_id().to_string());
        assert!(stable.as_str().starts_with("sym_"));
        assert_eq!(stable.as_str().len(), 68);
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
        let key =
            crate::types::relation::StableSymbolKey::for_entity("src/A.java", "A::save", &entity);
        let node = GraphNode::from_entity("src/A.java", "A::save", &entity, &key);
        assert_eq!(node.kind.as_str(), NodeKind::SYMBOL);
        assert_eq!(node.subtype.as_deref(), Some("method"));
        assert_eq!(node.id.as_str(), key.stable_id().to_string());
        assert_eq!(node.stable_id, key.stable_id().0);
        assert_eq!(node.scoped_name.as_deref(), Some("A::save"));
        assert_eq!(node.signature.as_deref(), Some("save(Order)"));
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
        assert_eq!(edge.relation_type, Some(RelationType::DirectCall));
        assert_eq!(edge.call_context.as_deref(), Some("direct"));
        assert!(!edge.is_external);
        assert!(!edge.edge_id.is_empty());
    }

    #[test]
    fn external_direct_call_keeps_extracted_confidence() {
        let relation = ResolvedRelation {
            caller: EntityId(1),
            callee_id: None,
            callee_name: "printf".to_string(),
            relation_type: RelationType::DirectCall,
            span: Span::default(),
            is_external: true,
            external_type: None,
            callee_symbol: None,
            stdlib_category: None,
            owner_type: None,
            call_context: crate::types::relation::CallContext::Direct,
            overload_signature: None,
            call_frequency: 1,
            cfg_condition: None,
        };
        let edge = GraphEdge::from_relation(
            NodeId::symbol("src/A.java", "A::run"),
            NodeId("xsym_abc".to_string()),
            &relation,
            "src/A.java",
        )
        .expect("edge");
        assert_eq!(edge.confidence, Confidence::Extracted);
        assert!(edge.is_external);
        assert_eq!(edge.query_relation(), "call.direct");
        assert_eq!(edge.query_domain(), "call");
    }

    #[test]
    fn non_direct_relation_is_inferred() {
        let relation = ResolvedRelation {
            caller: EntityId(1),
            callee_id: Some(EntityId(2)),
            callee_name: "save".to_string(),
            relation_type: RelationType::InstanceMethodCall,
            span: Span::default(),
            is_external: false,
            external_type: None,
            callee_symbol: None,
            stdlib_category: None,
            owner_type: None,
            call_context: crate::types::relation::CallContext::InstanceMethod {
                receiver_type: "OrderService".to_string(),
            },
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
        assert_eq!(edge.confidence, Confidence::Inferred);
        assert_eq!(edge.query_relation(), "call.method");
    }

    #[test]
    fn confidence_scales_by_evidence_then_externality() {
        let options = GraphCommunityOptions::default();
        assert_eq!(options.confidence_scale(Confidence::Extracted, false), 1.0);
        assert_eq!(options.confidence_scale(Confidence::Inferred, false), 0.5);
        assert_eq!(options.confidence_scale(Confidence::Heuristic, false), 0.5);
        assert_eq!(options.confidence_scale(Confidence::Extracted, true), 0.5);
        assert_eq!(Confidence::Extracted.to_string(), "extracted");
        assert_eq!(Confidence::Heuristic.to_string(), "heuristic");
    }

    #[test]
    fn subgraph_serializes_to_node_link_shape() {
        let graph = SubGraph {
            nodes: vec![GraphNode::new(
                NodeId::file("src/a.rs"),
                NodeKind(NodeKind::FILE.to_string()),
                "a",
            )],
            edges: Vec::new(),
        };
        let bytes = graph.to_node_link_json().expect("serialize");
        let value: serde_json::Value = serde_json::from_slice(&bytes).expect("parse");
        assert!(value.get("nodes").is_some());
        assert!(value.get("links").is_some());
    }
}
