//! Project-level resolution from facts to a contract graph.
//!
//! This is the deterministic join stage: route prefixes, DTO families, mapper
//! bindings, statement tables and frontend calls are combined into nodes and
//! edges. Unresolved references are reported, never silently dropped.

use std::collections::BTreeMap;

use cce_types::{
    CONTRACT_GRAPH_SCHEMA_VERSION, Confidence, ContractGraphSnapshot, EdgeKind, EntityKind,
    Evidence, GraphEdge, GraphNode, NodeId, NodeKind, StableSymbolKey,
};

/// Symbol node identity for one owner-method pair.
///
/// The quadruple (file, scoped name, method kind, empty discriminator
/// inputs) is hashed with the same rule the symbol graph applies to live
/// entities, so the contract graph and the symbol graph name the same
/// source method with the same stable id.
fn handler_symbol_id(file: &str, owner: &str, method: &str) -> NodeId {
    let key = StableSymbolKey::synthetic(file, &format!("{owner}::{method}"), EntityKind::Method);
    NodeId::stable_symbol(&key)
}

use crate::facts::{
    FactPayload, MapperFact, RouteFact, SemanticConfig, SemanticFact, SqlStatementFact,
    TableRefFact, TypeFact,
};
use crate::util::simple_name;

/// A reference the resolver could not bind.
pub use cce_types::UnresolvedReference as Unresolved;

/// Resolved contract graph plus blind spots.
#[derive(Debug, Clone, Default)]
pub struct ContractGraph {
    /// Nodes sorted by id.
    pub nodes: Vec<GraphNode>,
    /// Edges sorted by source, kind and target.
    pub edges: Vec<GraphEdge>,
    /// References the resolver could not bind, sorted by file and subject.
    pub unresolved: Vec<Unresolved>,
}

impl ContractGraph {
    /// Node lookup by canonical id.
    pub fn node(&self, id: &NodeId) -> Option<&GraphNode> {
        self.nodes
            .binary_search_by(|node| node.id.cmp(id))
            .ok()
            .and_then(|index| self.nodes.get(index))
    }

    /// Nodes of one kind, in id order.
    pub fn nodes_of_kind<'a>(&'a self, kind: &'a str) -> impl Iterator<Item = &'a GraphNode> + 'a {
        self.nodes
            .iter()
            .filter(move |node| node.kind.as_str() == kind)
    }

    /// Outgoing edges of one node, in kind and target order.
    pub fn edges_from<'a>(&'a self, id: &'a NodeId) -> impl Iterator<Item = &'a GraphEdge> + 'a {
        self.edges.iter().filter(move |edge| &edge.from == id)
    }

    /// Persistable form of this graph.
    pub fn to_snapshot(&self) -> ContractGraphSnapshot {
        ContractGraphSnapshot {
            schema_version: CONTRACT_GRAPH_SCHEMA_VERSION,
            nodes: self.nodes.clone(),
            edges: self.edges.clone(),
            unresolved: self.unresolved.clone(),
        }
    }

    /// Rebuild a graph from a persisted payload.
    ///
    /// Readers reject payloads written by a different schema version instead
    /// of projecting a shape they cannot interpret; an empty node list is a
    /// legitimate "no contract nodes" graph.
    pub fn from_snapshot(snapshot: ContractGraphSnapshot) -> Result<Self, ContractSnapshotError> {
        if snapshot.schema_version != CONTRACT_GRAPH_SCHEMA_VERSION {
            return Err(ContractSnapshotError::SchemaVersion {
                found: snapshot.schema_version,
                expected: CONTRACT_GRAPH_SCHEMA_VERSION,
            });
        }
        Ok(Self {
            nodes: snapshot.nodes,
            edges: snapshot.edges,
            unresolved: snapshot.unresolved,
        })
    }
}

/// Why a persisted contract graph payload cannot be projected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContractSnapshotError {
    /// Payload written by an incompatible schema version.
    SchemaVersion { found: u32, expected: u32 },
}

impl std::fmt::Display for ContractSnapshotError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SchemaVersion { found, expected } => write!(
                formatter,
                "contract graph payload schema {found} is not readable (expected {expected})"
            ),
        }
    }
}

impl std::error::Error for ContractSnapshotError {}

/// Resolve all facts into a deterministic graph.
///
/// The input order does not matter: facts are sorted by file, span and id
/// before resolution, so two builds over the same fact set produce the same
/// graph and the same blind spots.
pub fn resolve(facts: &[SemanticFact], config: &SemanticConfig) -> ContractGraph {
    let ordered = ordered_facts(facts);
    let mut builder = Builder::new(config);
    builder.index_types(&ordered);
    builder.emit_types();
    builder.emit_fields(&ordered);
    builder.emit_mappers(&ordered);
    builder.emit_routes(&ordered);
    builder.emit_http_calls(&ordered);
    builder.emit_channels(&ordered);
    builder.emit_ui(&ordered);
    builder.finish()
}

fn ordered_facts(facts: &[SemanticFact]) -> Vec<&SemanticFact> {
    let mut ordered: Vec<&SemanticFact> = facts.iter().collect();
    ordered.sort_by(|left, right| {
        left.file
            .cmp(&right.file)
            .then_with(|| left.span.start_byte.cmp(&right.span.start_byte))
            .then_with(|| left.span.end_byte.cmp(&right.span.end_byte))
            .then_with(|| left.id.cmp(&right.id))
    });
    ordered.dedup_by(|left, right| left.file == right.file && left.id == right.id);
    ordered
}

/// Canonical node key of a type fact.
///
/// Java facts carry the package-qualified name; languages without packages
/// fall back to the declared name.
fn type_key(fact: &TypeFact) -> String {
    fact.qualified_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(&fact.name)
        .to_string()
}

fn node_id(namespace: &str, key: &str) -> Option<NodeId> {
    NodeId::new(namespace, key).ok()
}

/// Whether a MyBatis declared type can participate in contract edges.
///
/// Primitive and container style names never identify a project type, so
/// linking them would only produce blind-spot noise. The resolver stays
/// silent on these names and only reports genuinely missing project types.
fn is_linkable_mybatis_type(raw: Option<&str>) -> bool {
    let Some(raw) = raw else {
        return false;
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    let simple = trimmed
        .rsplit('.')
        .next()
        .unwrap_or(trimmed)
        .trim()
        .trim_end_matches("[]")
        .to_ascii_lowercase();
    if simple.is_empty() {
        return false;
    }
    !matches!(
        simple.as_str(),
        "void"
            | "string"
            | "object"
            | "integer"
            | "int"
            | "long"
            | "short"
            | "byte"
            | "boolean"
            | "double"
            | "float"
            | "char"
            | "character"
            | "bigdecimal"
            | "biginteger"
            | "date"
            | "map"
            | "hashmap"
            | "list"
            | "arraylist"
            | "collection"
            | "set"
    )
}

fn normalize_table(raw: &str, prefixes: &[String]) -> String {
    let table = raw.trim().to_ascii_lowercase();
    let mut prefixes: Vec<String> = prefixes
        .iter()
        .map(|prefix| prefix.trim().to_ascii_lowercase())
        .filter(|prefix| !prefix.is_empty())
        .collect();
    // Longest prefix first so overlapping prefixes strip deterministically.
    prefixes.sort_by(|left, right| right.len().cmp(&left.len()).then_with(|| left.cmp(right)));
    for prefix in prefixes {
        if let Some(rest) = table.strip_prefix(&prefix) {
            let rest = rest.trim_start_matches('_');
            if !rest.is_empty() {
                return rest.to_string();
            }
        }
    }
    table
}

struct TypeEntry {
    file: String,
    fact: TypeFact,
}

enum TypeLookup {
    Found(NodeId),
    Missing,
    Ambiguous(usize),
}

struct Builder<'a> {
    config: &'a SemanticConfig,
    nodes: BTreeMap<NodeId, GraphNode>,
    edges: Vec<GraphEdge>,
    edge_positions: BTreeMap<(NodeId, NodeId, EdgeKind), usize>,
    unresolved: Vec<Unresolved>,
    types: BTreeMap<NodeId, TypeEntry>,
    types_by_simple: BTreeMap<String, Vec<NodeId>>,
    fields_by_name: BTreeMap<String, Vec<NodeId>>,
}

impl<'a> Builder<'a> {
    fn new(config: &'a SemanticConfig) -> Self {
        Self {
            config,
            nodes: BTreeMap::new(),
            edges: Vec::new(),
            edge_positions: BTreeMap::new(),
            unresolved: Vec::new(),
            types: BTreeMap::new(),
            types_by_simple: BTreeMap::new(),
            fields_by_name: BTreeMap::new(),
        }
    }

    fn index_types(&mut self, facts: &[&SemanticFact]) {
        for fact in facts {
            let FactPayload::Type(item) = &fact.payload else {
                continue;
            };
            let id = NodeId::dto(&type_key(item));
            if self.types.contains_key(&id) {
                continue;
            }
            self.types.insert(
                id.clone(),
                TypeEntry {
                    file: fact.file.clone(),
                    fact: item.clone(),
                },
            );
            self.types_by_simple
                .entry(item.name.clone())
                .or_default()
                .push(id);
        }
    }

    fn lookup_type(&self, raw: &str) -> TypeLookup {
        let raw = raw.trim();
        if raw.is_empty() {
            return TypeLookup::Missing;
        }
        let qualified = NodeId::dto(raw);
        if self.types.contains_key(&qualified) {
            return TypeLookup::Found(qualified);
        }
        match self.types_by_simple.get(simple_name(raw)) {
            None => TypeLookup::Missing,
            Some(ids) if ids.len() == 1 => {
                TypeLookup::Found(ids.first().cloned().unwrap_or_else(|| NodeId::dto(raw)))
            }
            Some(ids) => TypeLookup::Ambiguous(ids.len()),
        }
    }

    fn emit_types(&mut self) {
        let entries: Vec<(NodeId, TypeEntry)> = self
            .types
            .iter()
            .map(|(id, entry)| {
                (
                    id.clone(),
                    TypeEntry {
                        file: entry.file.clone(),
                        fact: entry.fact.clone(),
                    },
                )
            })
            .collect();
        for (id, entry) in entries {
            let mut node = GraphNode::new(
                id.clone(),
                NodeKind(NodeKind::DTO.to_string()),
                entry.fact.name.clone(),
            )
            .with_file(entry.file.clone())
            .with_subtype(entry.fact.type_kind.clone());
            if let Some(table) = &entry.fact.table_name {
                node = node.with_attr("table_name", table.clone());
            }
            for annotation in &entry.fact.annotations {
                node = node.with_attr(format!("annotation.{annotation}"), "true");
            }
            self.nodes.insert(id.clone(), node);
            for super_type in &entry.fact.super_types {
                self.link_super_type(&id, &entry, super_type);
            }
            self.emit_managed_entity(&id, &entry);
        }
    }

    fn link_super_type(&mut self, id: &NodeId, entry: &TypeEntry, super_type: &str) {
        let evidence = Evidence::file(entry.file.clone()).with_symbol(entry.fact.name.clone());
        match self.lookup_type(super_type) {
            TypeLookup::Found(target) => {
                self.push_edge(
                    id.clone(),
                    target,
                    EdgeKind::DTO_EXTENDS,
                    Confidence::Inferred,
                    evidence,
                );
            }
            TypeLookup::Missing => self.unresolved.push(Unresolved {
                subject: format!("{} extends {super_type}", entry.fact.name),
                kind: EdgeKind::DTO_EXTENDS.to_string(),
                reason: "super type is not present in the indexed sources".to_string(),
                file: entry.file.clone(),
            }),
            TypeLookup::Ambiguous(count) => self.unresolved.push(Unresolved {
                subject: format!("{} extends {super_type}", entry.fact.name),
                kind: EdgeKind::DTO_EXTENDS.to_string(),
                reason: format!("super type name matches {count} indexed types"),
                file: entry.file.clone(),
            }),
        }
    }

    fn emit_managed_entity(&mut self, id: &NodeId, entry: &TypeEntry) {
        let managed = entry.fact.super_types.iter().find_map(|super_type| {
            let simple = simple_name(super_type);
            match simple {
                "BaseMapper" | "BaseMapperX" | "MPJBaseMapper" | "JpaRepository"
                | "CrudRepository" | "IService" => entry.fact.generic_args.first().cloned(),
                "ServiceImpl" => entry.fact.generic_args.last().cloned(),
                _ => None,
            }
        });
        let Some(entity) = managed else {
            return;
        };
        let entity = entity.trim();
        if entity.is_empty() {
            return;
        }
        let evidence = Evidence::file(entry.file.clone())
            .with_symbol(entry.fact.name.clone())
            .with_detail("generic entity argument");
        match self.lookup_type(entity) {
            TypeLookup::Found(target) => {
                self.push_edge(
                    id.clone(),
                    target,
                    EdgeKind::SQL_MANAGES_ENTITY,
                    Confidence::Inferred,
                    evidence,
                );
            }
            TypeLookup::Missing => self.unresolved.push(Unresolved {
                subject: format!("{} manages {entity}", entry.fact.name),
                kind: EdgeKind::SQL_MANAGES_ENTITY.to_string(),
                reason: "managed entity is not present in the indexed sources".to_string(),
                file: entry.file.clone(),
            }),
            TypeLookup::Ambiguous(count) => self.unresolved.push(Unresolved {
                subject: format!("{} manages {entity}", entry.fact.name),
                kind: EdgeKind::SQL_MANAGES_ENTITY.to_string(),
                reason: format!("managed entity name matches {count} indexed types"),
                file: entry.file.clone(),
            }),
        }
    }

    fn emit_fields(&mut self, facts: &[&SemanticFact]) {
        for fact in facts {
            let FactPayload::Field(field) = &fact.payload else {
                continue;
            };
            let owner = match self.lookup_type(&field.owner) {
                TypeLookup::Found(owner) => owner,
                TypeLookup::Missing => {
                    self.unresolved.push(Unresolved {
                        subject: format!("{}.{}", field.owner, field.name),
                        kind: EdgeKind::DTO_HAS_FIELD.to_string(),
                        reason: "field owner type is not present in the indexed sources"
                            .to_string(),
                        file: fact.file.clone(),
                    });
                    continue;
                }
                TypeLookup::Ambiguous(count) => {
                    self.unresolved.push(Unresolved {
                        subject: format!("{}.{}", field.owner, field.name),
                        kind: EdgeKind::DTO_HAS_FIELD.to_string(),
                        reason: format!("field owner name matches {count} indexed types"),
                        file: fact.file.clone(),
                    });
                    continue;
                }
            };
            let Some(field_id) = node_id("field", &format!("{}.{}", owner.key(), field.name))
            else {
                continue;
            };
            let mut node = GraphNode::new(
                field_id.clone(),
                NodeKind("field".to_string()),
                field.name.clone(),
            )
            .with_file(fact.file.clone())
            .with_parent(owner.clone())
            .with_attr("type", field.type_name.clone());
            if field.required {
                node = node.with_attr("required", "true");
            }
            if !field.persistent {
                node = node.with_attr("persistent", "false");
            }
            if let Some(serialized) = &field.serialized_name {
                node = node.with_attr("serialized_name", serialized.clone());
            }
            self.nodes.insert(field_id.clone(), node);
            self.fields_by_name
                .entry(field.name.clone())
                .or_default()
                .push(field_id.clone());
            self.push_edge(
                owner,
                field_id,
                EdgeKind::DTO_HAS_FIELD,
                Confidence::Extracted,
                Evidence::file(fact.file.clone()).with_symbol(field.name.clone()),
            );
        }
    }

    fn emit_mappers(&mut self, facts: &[&SemanticFact]) {
        let mut namespaces: BTreeMap<String, (String, MapperFact)> = BTreeMap::new();
        for fact in facts {
            if let FactPayload::Mapper(mapper) = &fact.payload {
                namespaces
                    .entry(mapper.namespace.clone())
                    .or_insert_with(|| (fact.file.clone(), mapper.clone()));
            }
        }
        for (namespace, (file, mapper)) in &namespaces {
            let Some(xml_id) = node_id("mapper", namespace) else {
                continue;
            };
            let mut xml_node = GraphNode::new(
                xml_id.clone(),
                NodeKind(NodeKind::MAPPER.to_string()),
                namespace.clone(),
            )
            .with_file(file.clone());
            for result_type in &mapper.result_map_types {
                xml_node = xml_node.with_attr(format!("result_type.{result_type}"), "true");
            }
            self.nodes.insert(xml_id.clone(), xml_node);

            let mapper_type = simple_name(namespace);
            match self.lookup_type(mapper_type) {
                TypeLookup::Found(target) => {
                    let evidence = self
                        .types
                        .get(&target)
                        .map(|entry| Evidence::file(entry.file.clone()))
                        .unwrap_or_else(|| Evidence::file(file.clone()))
                        .with_symbol(mapper_type.to_string());
                    self.push_edge(
                        target,
                        xml_id.clone(),
                        EdgeKind::SQL_BINDS_XML,
                        Confidence::Inferred,
                        evidence,
                    );
                }
                TypeLookup::Missing => self.unresolved.push(Unresolved {
                    subject: namespace.clone(),
                    kind: EdgeKind::SQL_BINDS_XML.to_string(),
                    reason: "mapper interface is not present in the indexed sources".to_string(),
                    file: file.clone(),
                }),
                TypeLookup::Ambiguous(count) => self.unresolved.push(Unresolved {
                    subject: namespace.clone(),
                    kind: EdgeKind::SQL_BINDS_XML.to_string(),
                    reason: format!("mapper interface name matches {count} indexed types"),
                    file: file.clone(),
                }),
            }
            for result_type in &mapper.result_map_types {
                self.emit_dto_edge(
                    &xml_id,
                    file,
                    Some(result_type),
                    EdgeKind::SQL_RETURNS,
                    "result mapping",
                    namespace,
                );
            }

            for fragment in &mapper.sql_fragments {
                let Some(fragment_id) = node_id("sql", &format!("{namespace}.{fragment}")) else {
                    continue;
                };
                let node = GraphNode::new(
                    fragment_id.clone(),
                    NodeKind(NodeKind::SQL_STATEMENT.to_string()),
                    fragment.clone(),
                )
                .with_file(file.clone())
                .with_parent(xml_id.clone())
                .with_attr("fragment", "true");
                self.nodes.insert(fragment_id, node);
            }
        }

        for fact in facts {
            let FactPayload::SqlStatement(statement) = &fact.payload else {
                continue;
            };
            self.emit_statement(fact, statement);
        }
        for fact in facts {
            let FactPayload::TableRef(reference) = &fact.payload else {
                continue;
            };
            self.emit_table_ref(fact, reference);
        }
    }

    fn emit_statement(&mut self, fact: &SemanticFact, statement: &SqlStatementFact) {
        let Some(statement_id) =
            node_id("sql", &format!("{}.{}", statement.namespace, statement.id))
        else {
            return;
        };
        let mut node = GraphNode::new(
            statement_id.clone(),
            NodeKind(NodeKind::SQL_STATEMENT.to_string()),
            statement.id.clone(),
        )
        .with_file(fact.file.clone())
        .with_attr("operation", statement.operation.clone());
        if let Some(parent) = node_id("mapper", &statement.namespace)
            && self.nodes.contains_key(&parent)
        {
            node = node.with_parent(parent);
        }
        self.nodes.insert(statement_id.clone(), node);
        for include in &statement.include_refs {
            let (target_namespace, fragment) = match include.rsplit_once('.') {
                Some((namespace, fragment)) => (namespace.to_string(), fragment.to_string()),
                None => (statement.namespace.clone(), include.clone()),
            };
            let Some(target) = node_id("sql", &format!("{target_namespace}.{fragment}")) else {
                continue;
            };
            if !self.nodes.contains_key(&target) {
                self.unresolved.push(Unresolved {
                    subject: format!("{} includes {include}", statement.id),
                    kind: EdgeKind::SQL_INCLUDES.to_string(),
                    reason: "included SQL fragment is not defined".to_string(),
                    file: fact.file.clone(),
                });
                continue;
            }
            self.push_edge(
                statement_id.clone(),
                target,
                EdgeKind::SQL_INCLUDES,
                Confidence::Extracted,
                Evidence::file(fact.file.clone()).with_symbol(statement.id.clone()),
            );
        }
        let subject = format!("{}.{}", statement.namespace, statement.id);
        if is_linkable_mybatis_type(statement.parameter_type.as_deref()) {
            self.emit_dto_edge(
                &statement_id,
                &fact.file,
                statement.parameter_type.as_deref(),
                EdgeKind::SQL_ACCEPTS,
                "parameter type",
                &subject,
            );
        }
        if is_linkable_mybatis_type(statement.result_type.as_deref()) {
            self.emit_dto_edge(
                &statement_id,
                &fact.file,
                statement.result_type.as_deref(),
                EdgeKind::SQL_RETURNS,
                "result type",
                &subject,
            );
        }
    }

    fn emit_table_ref(&mut self, fact: &SemanticFact, reference: &TableRefFact) {
        let Some(statement_id) = node_id(
            "sql",
            &format!("{}.{}", reference.namespace, reference.statement_id),
        ) else {
            return;
        };
        let table = normalize_table(&reference.table, &self.config.table_prefixes);
        let table_id = NodeId::table(&table);
        self.nodes.entry(table_id.clone()).or_insert_with(|| {
            GraphNode::new(
                table_id.clone(),
                NodeKind(NodeKind::TABLE.to_string()),
                table.clone(),
            )
        });
        let kind = match reference.access.as_str() {
            "write" => EdgeKind::SQL_WRITES_TABLE,
            "lock" => EdgeKind::SQL_LOCKS_TABLE,
            _ => EdgeKind::SQL_READS_TABLE,
        };
        let mut evidence = Evidence::file(fact.file.clone())
            .with_symbol(reference.statement_id.clone())
            .with_detail(format!("statement operation {}", reference.access));
        if let Some(qualified) = &reference.qualified_table {
            evidence = Evidence::file(fact.file.clone())
                .with_symbol(reference.statement_id.clone())
                .with_detail(format!("{} via {qualified}", reference.access));
        }
        self.push_edge(
            statement_id,
            table_id,
            kind,
            Confidence::Extracted,
            evidence,
        );
    }

    fn emit_routes(&mut self, facts: &[&SemanticFact]) {
        let mut class_paths: BTreeMap<String, Vec<RouteFact>> = BTreeMap::new();
        let mut method_routes: Vec<(&SemanticFact, &RouteFact)> = Vec::new();
        for fact in facts {
            let FactPayload::Route(route) = &fact.payload else {
                continue;
            };
            if route.class_level {
                class_paths
                    .entry(route.owner.clone())
                    .or_default()
                    .push(route.clone());
            } else {
                method_routes.push((fact, route));
            }
        }
        for (fact, route) in method_routes {
            let mut prefixes: Vec<String> = class_paths
                .get(&route.owner)
                .map(|routes| {
                    routes
                        .iter()
                        .flat_map(|class_route| class_route.paths.clone())
                        .collect()
                })
                .unwrap_or_default();
            if prefixes.is_empty() {
                prefixes.push(String::new());
            }
            let verbs = if route.http_methods.is_empty() {
                vec!["ANY".to_string()]
            } else {
                route.http_methods.clone()
            };
            let handler = self.lookup_type(&route.owner);
            // The endpoint is handled by a method, not only by the controller
            // type. The symbol node id is the stable digest of the same
            // file/scoped-name/kind quadruple the symbol resolver registers,
            // so impact analysis can leave the contract projection and rejoin
            // the symbol graph on the same identity.
            let handler_symbol = if route.method.is_empty() {
                None
            } else {
                let symbol = handler_symbol_id(&fact.file, &route.owner, &route.method);
                self.nodes.entry(symbol.clone()).or_insert_with(|| {
                    GraphNode::new(
                        symbol.clone(),
                        NodeKind(NodeKind::SYMBOL.to_string()),
                        route.method.clone(),
                    )
                    .with_file(fact.file.clone())
                    .with_attr("owner", route.owner.clone())
                    .with_scoped_name(format!("{}::{}", route.owner, route.method))
                });
                Some(symbol)
            };
            for prefix in &prefixes {
                for path in &route.paths {
                    let full = join_paths(
                        self.config
                            .context_path
                            .as_deref()
                            .or(route.context_path.as_deref()),
                        prefix,
                        path,
                    );
                    for verb in &verbs {
                        let endpoint = NodeId::http(verb, &full);
                        self.nodes.entry(endpoint.clone()).or_insert_with(|| {
                            GraphNode::new(
                                endpoint.clone(),
                                NodeKind(NodeKind::HTTP_ENDPOINT.to_string()),
                                format!("{verb} {full}"),
                            )
                            .with_file(fact.file.clone())
                            .with_attr("verb", verb.clone())
                            .with_attr("path", full.clone())
                        });
                        let evidence = Evidence::file(fact.file.clone())
                            .with_symbol(format!("{}#{}", route.owner, route.method));
                        match &handler {
                            TypeLookup::Found(target) => {
                                self.push_edge(
                                    endpoint.clone(),
                                    target.clone(),
                                    EdgeKind::HTTP_HANDLED_BY,
                                    Confidence::Extracted,
                                    evidence.with_detail("spring mapping"),
                                );
                                if let Some(symbol) = &handler_symbol {
                                    self.push_edge(
                                        symbol.clone(),
                                        target.clone(),
                                        EdgeKind::STRUCT_DECLARES,
                                        Confidence::Extracted,
                                        Evidence::file(fact.file.clone())
                                            .with_symbol(route.method.clone()),
                                    );
                                }
                            }
                            TypeLookup::Missing => self.unresolved.push(Unresolved {
                                subject: format!("{verb} {full} -> {}", route.owner),
                                kind: EdgeKind::HTTP_HANDLED_BY.to_string(),
                                reason: "handler type is not present in the indexed sources"
                                    .to_string(),
                                file: fact.file.clone(),
                            }),
                            TypeLookup::Ambiguous(count) => self.unresolved.push(Unresolved {
                                subject: format!("{verb} {full} -> {}", route.owner),
                                kind: EdgeKind::HTTP_HANDLED_BY.to_string(),
                                reason: format!("handler name matches {count} indexed types"),
                                file: fact.file.clone(),
                            }),
                        }
                        if let Some(symbol) = &handler_symbol {
                            self.push_edge(
                                endpoint.clone(),
                                symbol.clone(),
                                EdgeKind::HTTP_HANDLED_BY,
                                Confidence::Extracted,
                                Evidence::file(fact.file.clone())
                                    .with_symbol(format!("{}#{}", route.owner, route.method))
                                    .with_detail("spring mapping method"),
                            );
                        }
                        let subject = format!("{verb} {full}");
                        self.emit_dto_edge(
                            &endpoint,
                            &fact.file,
                            route.request_type.as_deref(),
                            EdgeKind::DTO_ACCEPTS,
                            "request body",
                            &subject,
                        );
                        self.emit_dto_edge(
                            &endpoint,
                            &fact.file,
                            route.response_type.as_deref(),
                            EdgeKind::DTO_RETURNS,
                            "response body",
                            &subject,
                        );
                    }
                }
            }
        }
    }

    fn emit_http_calls(&mut self, facts: &[&SemanticFact]) {
        let endpoints: Vec<(String, String, NodeId)> = self
            .nodes
            .iter()
            .filter(|(_, node)| node.kind.as_str() == NodeKind::HTTP_ENDPOINT)
            .filter_map(|(id, node)| {
                let verb = node.attrs.get("verb")?.to_ascii_uppercase();
                let path = node.attrs.get("path")?.clone();
                Some((verb, path, id.clone()))
            })
            .collect();
        for fact in facts {
            let FactPayload::HttpCall(call) = &fact.payload else {
                continue;
            };
            let file_id = NodeId::file(&fact.file);
            self.nodes.entry(file_id.clone()).or_insert_with(|| {
                GraphNode::new(
                    file_id.clone(),
                    NodeKind(NodeKind::FILE.to_string()),
                    fact.file.clone(),
                )
                .with_file(fact.file.clone())
            });
            let path = normalize_call_path(&call.url);
            let declared_verb = call
                .http_method
                .as_deref()
                .map(|verb| verb.trim().to_ascii_uppercase())
                .filter(|verb| !verb.is_empty());
            let matched = match &declared_verb {
                Some(verb) => endpoints
                    .iter()
                    .find(|(endpoint_verb, endpoint_path, _)| {
                        endpoint_verb == verb && path_shape_matches(endpoint_path, &path)
                    })
                    .or_else(|| {
                        endpoints.iter().find(|(endpoint_verb, endpoint_path, _)| {
                            endpoint_verb == "ANY" && path_shape_matches(endpoint_path, &path)
                        })
                    })
                    .map(|(_, _, endpoint)| (endpoint.clone(), Confidence::Inferred)),
                None => {
                    let candidates: Vec<&(String, String, NodeId)> = endpoints
                        .iter()
                        .filter(|(_, endpoint_path, _)| path_shape_matches(endpoint_path, &path))
                        .collect();
                    match candidates.as_slice() {
                        [] => None,
                        [single] => Some((single.2.clone(), Confidence::Inferred)),
                        _ => {
                            self.unresolved.push(Unresolved {
                                subject: format!(
                                    "{} {}",
                                    declared_verb.as_deref().unwrap_or("ANY"),
                                    call.url
                                ),
                                kind: EdgeKind::HTTP_CALLS.to_string(),
                                reason: format!(
                                    "verb is not declared and {} route shapes match",
                                    candidates.len()
                                ),
                                file: fact.file.clone(),
                            });
                            continue;
                        }
                    }
                }
            };
            match matched {
                Some((endpoint, confidence)) => {
                    let detail = match &declared_verb {
                        Some(verb) => format!("{verb} url shape match"),
                        None => "url shape match without declared verb".to_string(),
                    };
                    self.push_edge(
                        file_id,
                        endpoint,
                        EdgeKind::HTTP_CALLS,
                        confidence,
                        Evidence::file(fact.file.clone())
                            .with_symbol(call.caller.clone())
                            .with_detail(detail),
                    );
                }
                None => self.unresolved.push(Unresolved {
                    subject: format!("{} {}", declared_verb.as_deref().unwrap_or("ANY"), call.url),
                    kind: EdgeKind::HTTP_CALLS.to_string(),
                    reason: "no backend endpoint matched".to_string(),
                    file: fact.file.clone(),
                }),
            }
        }
    }

    /// Bind a declared request or response type to the endpoint.
    fn emit_dto_edge(
        &mut self,
        endpoint: &NodeId,
        file: &str,
        raw_type: Option<&str>,
        kind: &'static str,
        label: &str,
        subject: &str,
    ) {
        let Some(raw) = raw_type else {
            return;
        };
        match self.lookup_type(raw) {
            TypeLookup::Found(target) => self.push_edge(
                endpoint.clone(),
                target,
                kind,
                Confidence::Extracted,
                Evidence::file(file.to_string()).with_detail(label),
            ),
            TypeLookup::Missing => self.unresolved.push(Unresolved {
                subject: format!("{subject} -> {raw}"),
                kind: kind.to_string(),
                reason: format!("{label} type is not present in the indexed sources"),
                file: file.to_string(),
            }),
            TypeLookup::Ambiguous(count) => self.unresolved.push(Unresolved {
                subject: format!("{subject} -> {raw}"),
                kind: kind.to_string(),
                reason: format!("{label} type name matches {count} indexed types"),
                file: file.to_string(),
            }),
        }
    }

    /// Code-side node that owns a fact: the handler symbol when the method is
    /// known, otherwise the file.
    fn code_node(&mut self, fact: &SemanticFact, owner: &str, method: &str) -> NodeId {
        if !owner.trim().is_empty() && !method.trim().is_empty() {
            let symbol = handler_symbol_id(&fact.file, owner, method);
            self.nodes.entry(symbol.clone()).or_insert_with(|| {
                GraphNode::new(
                    symbol.clone(),
                    NodeKind(NodeKind::SYMBOL.to_string()),
                    method.to_string(),
                )
                .with_file(fact.file.clone())
                .with_attr("owner", owner.to_string())
                .with_scoped_name(format!("{owner}::{method}"))
            });
            return symbol;
        }
        self.file_node(&fact.file)
    }

    fn file_node(&mut self, file: &str) -> NodeId {
        let file_id = NodeId::file(file);
        self.nodes.entry(file_id.clone()).or_insert_with(|| {
            GraphNode::new(
                file_id.clone(),
                NodeKind(NodeKind::FILE.to_string()),
                file.to_string(),
            )
            .with_file(file.to_string())
        });
        file_id
    }

    /// Message and cache channels declared by annotations or call sites.
    fn emit_channels(&mut self, facts: &[&SemanticFact]) {
        for fact in facts {
            let FactPayload::Channel(channel) = &fact.payload else {
                continue;
            };
            let key = channel.key.trim();
            if key.is_empty() {
                continue;
            }
            let detail = channel.detail.as_deref().unwrap_or("");
            let (target, kind, label) = match channel.channel_kind.as_str() {
                "mq" => {
                    let target = NodeId::event(key, None);
                    let kind = if detail == "consume" {
                        EdgeKind::MQ_CONSUMES
                    } else {
                        EdgeKind::MQ_PUBLISHES
                    };
                    (target, kind, format!("{detail} {key}"))
                }
                "cache" => {
                    let target = NodeId::cache(key);
                    let kind = if detail == "evict" {
                        EdgeKind::CACHE_EVICTS
                    } else {
                        EdgeKind::CACHE_CACHES
                    };
                    (target, kind, format!("{detail} {key}"))
                }
                _ => {
                    self.unresolved.push(Unresolved {
                        subject: format!("{}::{}", channel.owner, channel.method),
                        kind: format!("channel.{}", channel.channel_kind.trim()),
                        reason: "channel kind is not modeled by the contract resolver".to_string(),
                        file: fact.file.clone(),
                    });
                    continue;
                }
            };
            let node_kind = match channel.channel_kind.as_str() {
                "mq" => NodeKind::EVENT,
                _ => NodeKind::CACHE_KEY,
            };
            self.nodes.entry(target.clone()).or_insert_with(|| {
                GraphNode::new(
                    target.clone(),
                    NodeKind(node_kind.to_string()),
                    key.to_string(),
                )
                .with_attr("channel", channel.channel_kind.clone())
            });
            let source = self.code_node(fact, &channel.owner, &channel.method);
            self.push_edge(
                source,
                target,
                kind,
                Confidence::Inferred,
                Evidence::file(fact.file.clone())
                    .with_symbol(channel.method.clone())
                    .with_detail(label),
            );
        }
    }

    /// Front-end template fields bound to DTO fields by unique name.
    fn emit_ui(&mut self, facts: &[&SemanticFact]) {
        for fact in facts {
            let FactPayload::UiField(field) = &fact.payload else {
                continue;
            };
            let leaf = field
                .path
                .rsplit('.')
                .next()
                .unwrap_or(field.path.as_str())
                .trim();
            if leaf.is_empty() {
                continue;
            }
            let file_id = self.file_node(&fact.file);
            let candidates = self.fields_by_name.get(leaf).cloned();
            match candidates {
                Some(candidates) if candidates.len() == 1 => {
                    let target = candidates.first().cloned().expect("one candidate");
                    self.push_edge(
                        file_id,
                        target,
                        EdgeKind::UI_USES_FIELD,
                        Confidence::Heuristic,
                        Evidence::file(fact.file.clone())
                            .with_symbol(field.path.clone())
                            .with_detail(format!("{} binding", field.source_kind)),
                    );
                }
                Some(candidates) => self.unresolved.push(Unresolved {
                    subject: format!("{} uses {}", field.owner, field.path),
                    kind: EdgeKind::UI_USES_FIELD.to_string(),
                    reason: format!("field name matches {} DTO fields", candidates.len()),
                    file: fact.file.clone(),
                }),
                None => self.unresolved.push(Unresolved {
                    subject: format!("{} uses {}", field.owner, field.path),
                    kind: EdgeKind::UI_USES_FIELD.to_string(),
                    reason: "field name is not present in the indexed DTOs".to_string(),
                    file: fact.file.clone(),
                }),
            }
        }
    }

    fn push_edge(
        &mut self,
        from: NodeId,
        to: NodeId,
        kind: &str,
        confidence: Confidence,
        evidence: Evidence,
    ) {
        let Ok(kind) = EdgeKind::new(kind) else {
            debug_assert!(false, "edge kind constant must be a valid domain kind");
            return;
        };
        let key = (from.clone(), to.clone(), kind.clone());
        if let Some(position) = self.edge_positions.get(&key).copied() {
            if let Some(edge) = self.edges.get_mut(position) {
                if confidence.rank() > edge.confidence.rank() {
                    edge.confidence = confidence;
                }
                if !edge.evidence.contains(&evidence) {
                    edge.evidence.push(evidence);
                }
            }
            return;
        }
        self.edge_positions.insert(key, self.edges.len());
        self.edges
            .push(GraphEdge::new(from, to, kind, confidence).with_evidence(evidence));
    }

    fn finish(mut self) -> ContractGraph {
        let nodes: Vec<GraphNode> = self.nodes.into_values().collect();
        self.edges.sort_by(|left, right| {
            left.from
                .cmp(&right.from)
                .then_with(|| left.kind.cmp(&right.kind))
                .then_with(|| left.to.cmp(&right.to))
        });
        self.unresolved.sort_by(|left, right| {
            left.file
                .cmp(&right.file)
                .then_with(|| left.kind.cmp(&right.kind))
                .then_with(|| left.subject.cmp(&right.subject))
        });
        self.unresolved.dedup();
        ContractGraph {
            nodes,
            edges: self.edges,
            unresolved: self.unresolved,
        }
    }
}

fn join_paths(context: Option<&str>, class_path: &str, method: &str) -> String {
    let mut segments = Vec::new();
    for candidate in [context, Some(class_path), Some(method)] {
        let Some(candidate) = candidate else {
            continue;
        };
        for segment in candidate.split('/') {
            let segment = segment.trim();
            if !segment.is_empty() {
                segments.push(segment);
            }
        }
    }
    let mut out = String::from("/");
    out.push_str(&segments.join("/"));
    out
}

fn normalize_call_path(raw: &str) -> String {
    let without_query = raw.split(['?', '#']).next().unwrap_or(raw);
    let mut out = String::new();
    if !without_query.starts_with('/') {
        out.push('/');
    }
    let mut chars = without_query.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '$' && chars.peek() == Some(&'{') {
            chars.next();
            for inner in chars.by_ref() {
                if inner == '}' {
                    break;
                }
            }
            out.push_str("{id}");
        } else if ch == ':' {
            while let Some(inner) = chars.peek() {
                if inner.is_ascii_alphanumeric() || *inner == '_' {
                    chars.next();
                } else {
                    break;
                }
            }
            out.push_str("{id}");
        } else {
            out.push(ch);
        }
    }
    if out.len() > 1 {
        while out.ends_with('/') {
            out.pop();
        }
    }
    out
}

fn path_shape_matches(template: &str, actual: &str) -> bool {
    let template_parts: Vec<&str> = template.trim_matches('/').split('/').collect();
    let actual_parts: Vec<&str> = actual.trim_matches('/').split('/').collect();
    if template_parts.len() != actual_parts.len() {
        return false;
    }
    template_parts
        .iter()
        .zip(actual_parts.iter())
        .all(|(left, right)| (left.starts_with('{') && left.ends_with('}')) || left == right)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SemanticConfig, extract_file};

    fn java_controller() -> &'static str {
        r#"
@RestController
@RequestMapping("/order")
public class OrderController {
    @GetMapping("/{id}")
    public OrderRespVO get(Long id) { return null; }
}
class OrderRespVO {
    private Long id;
}
"#
    }

    #[test]
    fn joins_class_and_method_routes_with_context_path() {
        let facts = extract_file(
            "OrderController.java",
            "java",
            java_controller(),
            &SemanticConfig::default(),
        );
        let graph = resolve(&facts, &SemanticConfig::default());
        let endpoint = graph
            .nodes_of_kind(NodeKind::HTTP_ENDPOINT)
            .next()
            .expect("endpoint");
        assert_eq!(endpoint.id.as_str(), "http:GET:/order/{id}");
        assert!(
            graph
                .edges
                .iter()
                .any(|edge| edge.kind.as_str() == EdgeKind::HTTP_HANDLED_BY)
        );
    }

    #[test]
    fn context_path_is_joined_into_endpoint_keys() {
        let config = SemanticConfig {
            context_path: Some("/api".to_string()),
            ..SemanticConfig::default()
        };
        let facts = extract_file("OrderController.java", "java", java_controller(), &config);
        let graph = resolve(&facts, &config);
        assert!(
            graph
                .node(&NodeId::http("get", "/api/order/{id}"))
                .is_some()
        );
    }

    #[test]
    fn resolves_mapper_statements_and_quoted_tables() {
        let java = r#"
public interface OrderItemMapper extends BaseMapper<OrderItem> {}
public class OrderItem {}
"#;
        let xml = r#"
<mapper namespace="OrderItemMapper">
    <sql id="Base_Column_List">id, status</sql>
    <select id="list">SELECT * FROM `order_item` WHERE id = #{id}</select>
</mapper>
"#;
        let mut facts = extract_file(
            "OrderItemMapper.java",
            "java",
            java,
            &SemanticConfig::default(),
        );
        facts.extend(extract_file(
            "OrderItemMapper.xml",
            "xml",
            xml,
            &SemanticConfig::default(),
        ));
        let graph = resolve(&facts, &SemanticConfig::default());
        assert!(graph.node(&NodeId::table("order_item")).is_some());
        for kind in [
            EdgeKind::SQL_READS_TABLE,
            EdgeKind::SQL_BINDS_XML,
            EdgeKind::SQL_MANAGES_ENTITY,
        ] {
            assert!(
                graph.edges.iter().any(|edge| edge.kind.as_str() == kind),
                "missing edge {kind}"
            );
        }
    }

    #[test]
    fn table_prefixes_are_stripped_from_node_keys() {
        let xml = r#"
<mapper namespace="com.shop.OrderMapper">
    <select id="list">SELECT * FROM t_order WHERE id = #{id}</select>
</mapper>
"#;
        let config = SemanticConfig {
            table_prefixes: vec!["t_".to_string()],
            ..SemanticConfig::default()
        };
        let facts = extract_file("OrderMapper.xml", "xml", xml, &config);
        let graph = resolve(&facts, &config);
        assert!(graph.node(&NodeId::table("order")).is_some());
        assert!(graph.node(&NodeId::table("t_order")).is_none());
    }

    #[test]
    fn matches_frontend_calls_by_url_shape() {
        let ts = r#"
export function loadOrder(id: number) {
  return request<OrderRespVO>(`/order/${id}`)
}
"#;
        let mut facts = extract_file(
            "OrderController.java",
            "java",
            java_controller(),
            &SemanticConfig::default(),
        );
        facts.extend(extract_file(
            "api/order.ts",
            "typescript",
            ts,
            &SemanticConfig::default(),
        ));
        let graph = resolve(&facts, &SemanticConfig::default());
        assert!(
            graph
                .edges
                .iter()
                .any(|edge| edge.kind.as_str() == EdgeKind::HTTP_CALLS)
        );
        assert!(graph.unresolved.is_empty());
    }

    #[test]
    fn ambiguous_routes_without_a_declared_verb_stay_unresolved() {
        let java = r#"
@RestController
@RequestMapping("/order")
public class OrderController {
    @GetMapping("/status")
    public OrderRespVO read() { return null; }
    @PostMapping("/status")
    public OrderRespVO write() { return null; }
}
"#;
        let ts = r#"export const load = () => request<OrderRespVO>('/order/status')"#;
        let mut facts = extract_file(
            "OrderController.java",
            "java",
            java,
            &SemanticConfig::default(),
        );
        facts.extend(extract_file(
            "api/order.ts",
            "typescript",
            ts,
            &SemanticConfig::default(),
        ));
        let graph = resolve(&facts, &SemanticConfig::default());
        assert!(
            !graph
                .edges
                .iter()
                .any(|edge| edge.kind.as_str() == EdgeKind::HTTP_CALLS)
        );
        assert!(
            graph
                .unresolved
                .iter()
                .any(|item| item.kind == EdgeKind::HTTP_CALLS)
        );
    }

    #[test]
    fn unmatched_calls_are_reported_as_blind_spots() {
        let ts = r#"export const fetchUser = () => request<UserVO>('/user/1')"#;
        let facts = extract_file("api/user.ts", "typescript", ts, &SemanticConfig::default());
        let graph = resolve(&facts, &SemanticConfig::default());
        assert!(
            graph
                .unresolved
                .iter()
                .any(|item| item.kind == EdgeKind::HTTP_CALLS)
        );
    }

    #[test]
    fn ambiguous_simple_type_names_are_not_merged() {
        let first = r#"
package com.shop.order;
public class OrderVO {
    private String id;
}
"#;
        let second = r#"
package com.shop.item;
public class OrderVO {
    private String sku;
}
"#;
        let facts = extract_file("OrderVO.java", "java", first, &SemanticConfig::default());
        let mut all = extract_file(
            "item/OrderVO.java",
            "java",
            second,
            &SemanticConfig::default(),
        );
        all.extend(facts);
        let graph = resolve(&all, &SemanticConfig::default());
        assert!(graph.node(&NodeId::dto("com.shop.order.OrderVO")).is_some());
        assert!(graph.node(&NodeId::dto("com.shop.item.OrderVO")).is_some());
        assert!(
            graph
                .unresolved
                .iter()
                .any(|item| item.kind == EdgeKind::DTO_HAS_FIELD)
        );
    }

    #[test]
    fn undefined_includes_are_reported() {
        let xml = r#"
<mapper namespace="com.shop.OrderMapper">
    <select id="list">
        SELECT * FROM orders
        <include refid="Missing_Fragment"/>
    </select>
</mapper>
"#;
        let facts = extract_file("OrderMapper.xml", "xml", xml, &SemanticConfig::default());
        let graph = resolve(&facts, &SemanticConfig::default());
        assert!(
            graph
                .unresolved
                .iter()
                .any(|item| item.kind == EdgeKind::SQL_INCLUDES)
        );
        assert!(
            !graph
                .edges
                .iter()
                .any(|edge| edge.kind.as_str() == EdgeKind::SQL_INCLUDES)
        );
    }

    #[test]
    fn resolution_is_independent_of_input_order() {
        let mut facts = extract_file(
            "OrderController.java",
            "java",
            java_controller(),
            &SemanticConfig::default(),
        );
        facts.extend(extract_file(
            "api/order.ts",
            "typescript",
            r#"export const load = () => request<OrderRespVO>('/order/1')"#,
            &SemanticConfig::default(),
        ));
        let forward = resolve(&facts, &SemanticConfig::default());
        let mut reversed = facts.clone();
        reversed.reverse();
        let backward = resolve(&reversed, &SemanticConfig::default());
        assert_eq!(forward.nodes, backward.nodes);
        assert_eq!(forward.edges, backward.edges);
        assert_eq!(forward.unresolved, backward.unresolved);
    }

    #[test]
    fn resolution_is_deterministic() {
        let facts = extract_file(
            "OrderController.java",
            "java",
            java_controller(),
            &SemanticConfig::default(),
        );
        let first = resolve(&facts, &SemanticConfig::default());
        let second = resolve(&facts, &SemanticConfig::default());
        assert_eq!(first.nodes, second.nodes);
        assert_eq!(first.edges, second.edges);
    }

    #[test]
    fn binds_handler_symbol_and_request_response_dtos() {
        let java = r#"
@RestController
@RequestMapping("/order")
public class OrderController {
    @PostMapping("/create")
    public OrderRespVO create(@RequestBody OrderCreateReq req) { return null; }
}
class OrderRespVO {
    private Long id;
}
class OrderCreateReq {
    private String name;
}
"#;
        let facts = extract_file(
            "OrderController.java",
            "java",
            java,
            &SemanticConfig::default(),
        );
        let graph = resolve(&facts, &SemanticConfig::default());
        let endpoint = NodeId::http("post", "/order/create");
        assert!(graph.node(&endpoint).is_some(), "endpoint exists");
        let symbol = handler_symbol_id("OrderController.java", "OrderController", "create");
        assert!(symbol.as_str().starts_with("sym_"), "stable symbol id form");
        let symbol_node = graph.node(&symbol).expect("handler symbol node exists");
        assert_eq!(symbol_node.stable_id, symbol.as_str());
        assert_eq!(
            symbol_node.scoped_name.as_deref(),
            Some("OrderController::create")
        );
        assert!(
            graph.edges.iter().any(|edge| edge.from == endpoint
                && edge.to == symbol
                && edge.kind.as_str() == EdgeKind::HTTP_HANDLED_BY),
            "endpoint links to the handler symbol"
        );
        assert!(
            graph.edges.iter().any(|edge| edge.from == symbol
                && edge.to == NodeId::dto("OrderController")
                && edge.kind.as_str() == EdgeKind::STRUCT_DECLARES),
            "handler symbol declares the controller type"
        );
        assert!(
            graph.edges.iter().any(|edge| edge.from == endpoint
                && edge.to == NodeId::dto("OrderCreateReq")
                && edge.kind.as_str() == EdgeKind::DTO_ACCEPTS),
            "request body becomes a dto.accepts edge"
        );
        assert!(
            graph.edges.iter().any(|edge| edge.from == endpoint
                && edge.to == NodeId::dto("OrderRespVO")
                && edge.kind.as_str() == EdgeKind::DTO_RETURNS),
            "response body becomes a dto.returns edge"
        );
    }

    #[test]
    fn emits_message_and_cache_channels() {
        let java = r#"
@Service
public class OrderService {
    @Cacheable(value = "orders")
    public Order load(Long id) { return null; }
    @KafkaListener(topics = "order-created")
    public void onCreated(String payload) {}
    public void publish() { kafkaTemplate.send("order-paid", payload); }
}
"#;
        let facts = extract_file(
            "OrderService.java",
            "java",
            java,
            &SemanticConfig::default(),
        );
        let graph = resolve(&facts, &SemanticConfig::default());
        assert!(graph.node(&NodeId::event("order-created", None)).is_some());
        assert!(graph.node(&NodeId::event("order-paid", None)).is_some());
        assert!(graph.node(&NodeId::cache("orders")).is_some());
        let kinds: Vec<&str> = graph.edges.iter().map(|edge| edge.kind.as_str()).collect();
        assert!(kinds.contains(&EdgeKind::MQ_CONSUMES));
        assert!(kinds.contains(&EdgeKind::MQ_PUBLISHES));
        assert!(kinds.contains(&EdgeKind::CACHE_CACHES));
    }

    #[test]
    fn binds_template_fields_to_unique_dto_fields() {
        use crate::facts::{FactKind, UiFieldFact};
        use cce_types::Confidence;

        let java = r#"
class OrderVO {
    private String status;
}
"#;
        let mut facts = extract_file("OrderVO.java", "java", java, &SemanticConfig::default());
        facts.push(SemanticFact::new(
            "ui:Page.vue:form.status",
            FactKind::UiField,
            "Page.vue",
            Default::default(),
            Confidence::Extracted,
            FactPayload::UiField(UiFieldFact {
                owner: "Page".to_string(),
                path: "form.status".to_string(),
                source_kind: "binding".to_string(),
            }),
        ));
        let graph = resolve(&facts, &SemanticConfig::default());
        assert!(
            graph
                .edges
                .iter()
                .any(|edge| edge.kind.as_str() == EdgeKind::UI_USES_FIELD),
            "unique field names produce a ui.uses_field edge"
        );
    }

    #[test]
    fn links_statement_types_to_dtos_and_skips_primitives() {
        let java = r#"
public class OrderItem {}
public class OrderQuery {}
"#;
        let xml = r#"
<mapper namespace="OrderMapper">
    <select id="find" parameterType="OrderQuery" resultType="OrderItem">SELECT * FROM order_item</select>
    <select id="count" resultType="int">SELECT COUNT(*) FROM order_item</select>
</mapper>
"#;
        let mut facts = extract_file("Types.java", "java", java, &SemanticConfig::default());
        facts.extend(extract_file(
            "OrderMapper.xml",
            "xml",
            xml,
            &SemanticConfig::default(),
        ));
        let graph = resolve(&facts, &SemanticConfig::default());
        let statement = NodeId::new("sql", "OrderMapper.find").expect("statement id");
        assert!(
            graph
                .edges
                .iter()
                .any(|edge| edge.from == statement && edge.kind.as_str() == EdgeKind::SQL_ACCEPTS),
            "parameter type links the statement to its DTO"
        );
        assert!(
            graph
                .edges
                .iter()
                .any(|edge| edge.from == statement && edge.kind.as_str() == EdgeKind::SQL_RETURNS),
            "result type links the statement to its DTO"
        );
        let count = NodeId::new("sql", "OrderMapper.count").expect("statement id");
        assert!(
            !graph
                .edges
                .iter()
                .any(|edge| edge.from == count && edge.kind.as_str() == EdgeKind::SQL_RETURNS),
            "primitive result types stay silent without blind-spot noise"
        );
    }

    #[test]
    fn links_mapper_result_mappings_to_dtos() {
        let java = r#"
public class OrderItem {}
"#;
        let xml = r#"
<mapper namespace="OrderMapper">
    <resultMap id="BaseResultMap" type="OrderItem">
        <id column="id" property="id"/>
    </resultMap>
    <select id="list">SELECT * FROM order_item</select>
</mapper>
"#;
        let mut facts = extract_file("Item.java", "java", java, &SemanticConfig::default());
        facts.extend(extract_file(
            "OrderMapper.xml",
            "xml",
            xml,
            &SemanticConfig::default(),
        ));
        let graph = resolve(&facts, &SemanticConfig::default());
        let mapper = NodeId::new("mapper", "OrderMapper").expect("mapper id");
        assert!(
            graph
                .edges
                .iter()
                .any(|edge| edge.from == mapper && edge.kind.as_str() == EdgeKind::SQL_RETURNS),
            "mapper result mapping links the mapper to its DTO"
        );
    }

    #[test]
    fn unknown_channel_kinds_are_reported() {
        use crate::facts::{ChannelFact, FactKind};
        use cce_types::Confidence;
        let mut facts = extract_file(
            "OrderVO.java",
            "java",
            "class OrderVO { private String id; }",
            &SemanticConfig::default(),
        );
        facts.push(SemanticFact::new(
            "channel:OrderService::run:0",
            FactKind::Channel,
            "OrderService.java",
            Default::default(),
            Confidence::Extracted,
            FactPayload::Channel(ChannelFact {
                channel_kind: "perm".to_string(),
                key: "order:read".to_string(),
                owner: "OrderService".to_string(),
                method: "run".to_string(),
                detail: None,
            }),
        ));
        let graph = resolve(&facts, &SemanticConfig::default());
        assert!(
            graph
                .unresolved
                .iter()
                .any(|item| item.kind.contains("perm")),
            "unmodeled channel kinds surface as blind spots"
        );
    }
}
