//! Project-level resolution from facts to a contract graph.
//!
//! This is the deterministic join stage: route prefixes, DTO families, mapper
//! bindings, statement tables and frontend calls are combined into nodes and
//! edges. Unresolved references are reported, never silently dropped.

use std::collections::{BTreeMap, BTreeSet};

use cce_types::{Confidence, EdgeKind, Evidence, GraphEdge, GraphNode, NodeId, NodeKind};

use crate::facts::{
    FactPayload, MapperFact, RouteFact, SemanticConfig, SemanticFact, SqlStatementFact,
    TableRefFact, TypeFact,
};

/// Resolved contract graph plus blind spots.
#[derive(Debug, Clone, Default)]
pub struct ContractGraph {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    pub unresolved: Vec<Unresolved>,
}

/// A reference the resolver could not bind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unresolved {
    pub subject: String,
    pub kind: String,
    pub reason: String,
    pub file: String,
}

/// Resolve all facts into a deterministic graph.
pub fn resolve(facts: &[SemanticFact], config: &SemanticConfig) -> ContractGraph {
    let mut builder = Builder::new(config);
    builder.collect_types(facts);
    builder.emit_types();
    builder.emit_fields(facts);
    builder.emit_mappers(facts);
    builder.emit_routes(facts);
    builder.emit_http_calls(facts);
    builder.finish()
}

struct Builder<'a> {
    config: &'a SemanticConfig,
    nodes: BTreeMap<NodeId, GraphNode>,
    edges: Vec<GraphEdge>,
    unresolved: Vec<Unresolved>,
    types: BTreeMap<String, (String, TypeFact)>,
}

impl<'a> Builder<'a> {
    fn new(config: &'a SemanticConfig) -> Self {
        Self {
            config,
            nodes: BTreeMap::new(),
            edges: Vec::new(),
            unresolved: Vec::new(),
            types: BTreeMap::new(),
        }
    }

    fn collect_types(&mut self, facts: &[SemanticFact]) {
        for fact in facts {
            if let FactPayload::Type(item) = &fact.payload {
                self.types
                    .entry(item.name.clone())
                    .or_insert_with(|| (fact.file.clone(), item.clone()));
            }
        }
    }

    fn emit_types(&mut self) {
        let entries: Vec<(String, String, TypeFact)> = self
            .types
            .iter()
            .map(|(name, (file, item))| (name.clone(), file.clone(), item.clone()))
            .collect();
        for (name, file, item) in entries {
            let node_id = NodeId::dto(&name);
            let mut node = GraphNode::new(
                node_id.clone(),
                NodeKind(NodeKind::DTO.to_string()),
                name.clone(),
            )
            .with_file(file.clone())
            .with_subtype(item.type_kind.clone());
            if let Some(table) = &item.table_name {
                node = node.with_attr("table_name", table.clone());
            }
            for annotation in &item.annotations {
                node = node.with_attr(format!("annotation.{annotation}"), "true");
            }
            self.nodes.insert(node_id.clone(), node);
            for super_type in &item.super_types {
                let target = NodeId::dto(super_type);
                if self.types.contains_key(super_type) {
                    self.push_edge(
                        node_id.clone(),
                        target,
                        EdgeKind::DTO_EXTENDS,
                        Confidence::Extracted,
                        Evidence::file(&file).with_symbol(name.clone()),
                    );
                } else {
                    self.unresolved.push(Unresolved {
                        subject: format!("{name} extends {super_type}"),
                        kind: "dto.extends".to_string(),
                        reason: "super type is not present in the indexed sources".to_string(),
                        file: file.clone(),
                    });
                }
            }
            self.emit_managed_entity(&name, &file, &item);
        }
    }

    fn emit_managed_entity(&mut self, name: &str, file: &str, item: &TypeFact) {
        let managed = item.super_types.iter().find_map(|super_type| {
            let simple = super_type.rsplit('.').next().unwrap_or(super_type);
            match simple {
                "BaseMapper" | "BaseMapperX" | "MPJBaseMapper" | "JpaRepository"
                | "CrudRepository" | "IService" => item.generic_args.first().cloned(),
                "ServiceImpl" => item.generic_args.last().cloned(),
                _ => None,
            }
        });
        let Some(entity) = managed else {
            return;
        };
        let entity_name = entity
            .rsplit('.')
            .next()
            .unwrap_or(&entity)
            .trim()
            .to_string();
        if entity_name.is_empty() {
            return;
        }
        self.push_edge(
            NodeId::dto(name),
            NodeId::dto(&entity_name),
            EdgeKind::SQL_MANAGES_ENTITY,
            Confidence::Inferred,
            Evidence::file(file)
                .with_symbol(name.to_string())
                .with_detail("generic entity argument"),
        );
    }

    fn emit_fields(&mut self, facts: &[SemanticFact]) {
        for fact in facts {
            let FactPayload::Field(field) = &fact.payload else {
                continue;
            };
            let owner = NodeId::dto(&field.owner);
            if !self.nodes.contains_key(&owner) {
                continue;
            }
            let field_id = NodeId::new("field", &format!("{}.{}", field.owner, field.name))
                .unwrap_or_else(|_| NodeId(format!("field:{}", field.name)));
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
            self.push_edge(
                owner,
                field_id,
                EdgeKind::DTO_HAS_FIELD,
                Confidence::Extracted,
                Evidence::file(fact.file.clone()).with_symbol(field.name.clone()),
            );
        }
    }

    fn emit_mappers(&mut self, facts: &[SemanticFact]) {
        let mut namespaces: BTreeMap<String, (String, MapperFact)> = BTreeMap::new();
        for fact in facts {
            if let FactPayload::Mapper(mapper) = &fact.payload {
                namespaces
                    .entry(mapper.namespace.clone())
                    .or_insert_with(|| (fact.file.clone(), mapper.clone()));
            }
        }
        for (namespace, (file, mapper)) in &namespaces {
            let xml_id = NodeId::new("mapper", namespace)
                .unwrap_or_else(|_| NodeId(format!("mapper:{namespace}")));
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

            let mapper_type = namespace.rsplit('.').next().unwrap_or(namespace);
            if self.types.contains_key(mapper_type) {
                let type_file = self
                    .types
                    .get(mapper_type)
                    .map(|(type_file, _)| type_file.clone())
                    .unwrap_or_else(|| file.clone());
                self.push_edge(
                    NodeId::dto(mapper_type),
                    xml_id.clone(),
                    EdgeKind::SQL_BINDS_XML,
                    Confidence::Inferred,
                    Evidence::file(type_file).with_symbol(mapper_type.to_string()),
                );
            }
            for fragment in &mapper.sql_fragments {
                let fragment_id = NodeId::new("sql", &format!("{namespace}.{fragment}"))
                    .unwrap_or_else(|_| NodeId(format!("sql:{namespace}.{fragment}")));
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
        let statement_id = NodeId::new("sql", &format!("{}.{}", statement.namespace, statement.id))
            .unwrap_or_else(|_| NodeId(format!("sql:{}.{}", statement.namespace, statement.id)));
        let node = GraphNode::new(
            statement_id.clone(),
            NodeKind(NodeKind::SQL_STATEMENT.to_string()),
            statement.id.clone(),
        )
        .with_file(fact.file.clone())
        .with_attr("operation", statement.operation.clone());
        self.nodes.insert(statement_id.clone(), node);
        for include in &statement.include_refs {
            let target = NodeId::new("sql", &format!("{}.{include}", statement.namespace))
                .unwrap_or_else(|_| NodeId(format!("sql:{}.{include}", statement.namespace)));
            self.push_edge(
                statement_id.clone(),
                target,
                EdgeKind::SQL_INCLUDES,
                Confidence::Extracted,
                Evidence::file(fact.file.clone()).with_symbol(statement.id.clone()),
            );
        }
    }

    fn emit_table_ref(&mut self, fact: &SemanticFact, reference: &TableRefFact) {
        let statement_id = NodeId::new(
            "sql",
            &format!("{}.{}", reference.namespace, reference.statement_id),
        )
        .unwrap_or_else(|_| {
            NodeId(format!(
                "sql:{}.{}",
                reference.namespace, reference.statement_id
            ))
        });
        let table_id = NodeId::table(&reference.table);
        self.nodes.entry(table_id.clone()).or_insert_with(|| {
            GraphNode::new(
                table_id.clone(),
                NodeKind(NodeKind::TABLE.to_string()),
                reference.table.clone(),
            )
        });
        let kind = match reference.access.as_str() {
            "write" => EdgeKind::SQL_WRITES_TABLE,
            "lock" => EdgeKind::SQL_LOCKS_TABLE,
            _ => EdgeKind::SQL_READS_TABLE,
        };
        self.push_edge(
            statement_id,
            table_id,
            kind,
            Confidence::Extracted,
            Evidence::file(fact.file.clone())
                .with_symbol(reference.statement_id.clone())
                .with_detail(format!("statement operation {}", reference.access)),
        );
    }

    fn emit_routes(&mut self, facts: &[SemanticFact]) {
        let mut class_paths: BTreeMap<String, (String, Vec<RouteFact>)> = BTreeMap::new();
        let mut method_routes: Vec<(&SemanticFact, &RouteFact)> = Vec::new();
        for fact in facts {
            let FactPayload::Route(route) = &fact.payload else {
                continue;
            };
            if route.class_level {
                class_paths
                    .entry(route.owner.clone())
                    .or_insert_with(|| (fact.file.clone(), Vec::new()))
                    .1
                    .push(route.clone());
            } else {
                method_routes.push((fact, route));
            }
        }
        for (fact, route) in method_routes {
            let prefixes = class_paths
                .get(&route.owner)
                .map(|(_, routes)| {
                    routes
                        .iter()
                        .flat_map(|class_route| class_route.paths.clone())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let prefixes = if prefixes.is_empty() {
                vec![String::new()]
            } else {
                prefixes
            };
            let verbs = if route.http_methods.is_empty() {
                vec!["ANY".to_string()]
            } else {
                route.http_methods.clone()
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
                        self.push_edge(
                            endpoint,
                            NodeId::dto(&route.owner),
                            EdgeKind::HTTP_HANDLED_BY,
                            Confidence::Extracted,
                            Evidence::file(fact.file.clone())
                                .with_symbol(format!("{}#{}", route.owner, route.method))
                                .with_detail("spring mapping"),
                        );
                    }
                }
            }
        }
    }

    fn emit_http_calls(&mut self, facts: &[SemanticFact]) {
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
            let verb = call
                .http_method
                .clone()
                .unwrap_or_else(|| "GET".to_string())
                .to_ascii_uppercase();
            let path = normalize_call_path(&call.url);
            let matched = endpoints.iter().find(|(endpoint_verb, endpoint_path, _)| {
                (endpoint_verb == &verb || endpoint_verb == "ANY")
                    && path_shape_matches(endpoint_path, &path)
            });
            let file_id = NodeId::file(&fact.file);
            self.nodes.entry(file_id.clone()).or_insert_with(|| {
                GraphNode::new(
                    file_id.clone(),
                    NodeKind(NodeKind::FILE.to_string()),
                    fact.file.clone(),
                )
                .with_file(fact.file.clone())
            });
            match matched {
                Some((_, _, endpoint)) => self.push_edge(
                    file_id,
                    endpoint.clone(),
                    EdgeKind::HTTP_CALLS,
                    Confidence::Inferred,
                    Evidence::file(fact.file.clone())
                        .with_symbol(call.caller.clone())
                        .with_detail("url shape match"),
                ),
                None => self.unresolved.push(Unresolved {
                    subject: format!("{verb} {}", call.url),
                    kind: "http.calls".to_string(),
                    reason: "no backend endpoint matched".to_string(),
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
            return;
        };
        if self
            .edges
            .iter()
            .any(|edge| edge.from == from && edge.to == to && edge.kind == kind)
        {
            return;
        }
        self.edges
            .push(GraphEdge::new(from, to, kind, confidence).with_evidence(evidence));
    }

    fn finish(mut self) -> ContractGraph {
        let mut nodes: Vec<GraphNode> = self.nodes.into_values().collect();
        nodes.sort_by(|left, right| left.id.cmp(&right.id));
        self.edges.sort_by(|left, right| {
            left.from
                .cmp(&right.from)
                .then_with(|| left.kind.cmp(&right.kind))
                .then_with(|| left.to.cmp(&right.to))
        });
        self.unresolved.sort_by(|left, right| {
            left.file
                .cmp(&right.file)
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
            while let Some(inner) = chars.next() {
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

/// Helper for callers that only need the set of file paths touched by a graph.
pub fn files_touched(graph: &ContractGraph) -> BTreeSet<String> {
    graph
        .nodes
        .iter()
        .filter_map(|node| node.file.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SemanticConfig, extract_file};

    #[test]
    fn joins_class_and_method_routes_with_context_path() {
        let source = r#"
@RestController
@RequestMapping("/order")
public class OrderController {
    @GetMapping("/{id}")
    public OrderRespVO get(Long id) { return null; }
}
"#;
        let facts = extract_file(
            "OrderController.java",
            "java",
            source,
            &SemanticConfig::default(),
        );
        let graph = resolve(&facts, &SemanticConfig::default());
        let endpoint = graph
            .nodes
            .iter()
            .find(|node| node.kind.as_str() == NodeKind::HTTP_ENDPOINT)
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
    fn resolves_mapper_statements_and_quoted_tables() {
        let java = r#"
public interface OrderItemMapper extends BaseMapper<OrderItem> {}
"#;
        let xml = r#"
<mapper namespace="com.shop.OrderItemMapper">
    <sql id="Base_Column_List">id, status</sql>
    <statement id="ignored"/>
    <select id="list">SELECT * FROM `order_item` WHERE id = #{id}</select>
</mapper>
"#;
        let xml = xml.replace("<statement id=\"ignored\"/>", "");
        let mut facts = extract_file(
            "OrderItemMapper.java",
            "java",
            java,
            &SemanticConfig::default(),
        );
        facts.extend(extract_file(
            "OrderItemMapper.xml",
            "xml",
            &xml,
            &SemanticConfig::default(),
        ));
        let graph = resolve(&facts, &SemanticConfig::default());
        assert!(
            graph
                .nodes
                .iter()
                .any(|node| node.id.as_str() == "table:order_item")
        );
        assert!(
            graph
                .edges
                .iter()
                .any(|edge| edge.kind.as_str() == EdgeKind::SQL_READS_TABLE)
        );
        assert!(
            graph
                .edges
                .iter()
                .any(|edge| edge.kind.as_str() == EdgeKind::SQL_BINDS_XML)
        );
        assert!(
            graph
                .edges
                .iter()
                .any(|edge| edge.kind.as_str() == EdgeKind::SQL_MANAGES_ENTITY)
        );
    }

    #[test]
    fn matches_frontend_calls_by_url_shape() {
        let java = r#"
@RestController
@RequestMapping("/order")
public class OrderController {
    @GetMapping("/{id}")
    public OrderRespVO get(Long id) { return null; }
}
"#;
        let ts = r#"
export function loadOrder(id: number) {
  return request<OrderRespVO>(`/order/${id}`)
}
"#;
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
            graph
                .edges
                .iter()
                .any(|edge| edge.kind.as_str() == EdgeKind::HTTP_CALLS)
        );
        assert!(graph.unresolved.is_empty());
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
                .any(|item| item.kind == "http.calls")
        );
    }

    #[test]
    fn resolution_is_deterministic() {
        let source = r#"
@RestController
@RequestMapping("/order")
public class OrderController {
    @GetMapping("/{id}")
    public OrderRespVO get(Long id) { return null; }
}
"#;
        let facts = extract_file(
            "OrderController.java",
            "java",
            source,
            &SemanticConfig::default(),
        );
        let first = resolve(&facts, &SemanticConfig::default());
        let second = resolve(&facts, &SemanticConfig::default());
        assert_eq!(first.nodes, second.nodes);
        assert_eq!(first.edges, second.edges);
    }
}
