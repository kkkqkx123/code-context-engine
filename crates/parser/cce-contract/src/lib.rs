//! Framework semantic facts for the contract graph.
//!
//! This crate is the first stage of contract analysis. It turns source files
//! into file-scoped facts and deliberately stops there:
//!
//! - facts are deterministic and cacheable by `(blob_oid, extractor_version)`;
//! - no cross-file conclusion is made here, so partial facts are still useful;
//! - unknown languages and unsupported frameworks produce no facts, never an
//!   index failure.

pub mod extract;
pub mod facts;
pub mod resolve;
pub mod util;

pub use extract::{extract_file, is_mybatis_mapper, normalize_language};
pub use facts::{
    ChannelFact, ConfigFact, DEFAULT_MAX_FACTS_PER_FILE, FactBatch, FactKind, FactPayload,
    FieldFact, HttpCallFact, MapperFact, RouteFact, SEMANTIC_FACT_VERSION, SemanticConfig,
    SemanticFact, SqlStatementFact, TableRefFact, TypeFact, UiFieldFact,
};
pub use resolve::{ContractGraph, ContractSnapshotError, Unresolved, resolve};

#[cfg(test)]
mod tests {
    use super::*;
    use cce_types::Confidence;

    fn java_controller() -> &'static str {
        r#"
package com.shop.order;

import org.springframework.web.bind.annotation.*;

@RestController
@RequestMapping("/order")
public class OrderController {
    @Resource
    private OrderService orderService;

    @GetMapping("/{id}")
    public OrderRespVO get(@PathVariable Long id) {
        return orderService.get(id);
    }

    @PostMapping(value = "/create", consumes = "application/json")
    public OrderRespVO create(@RequestBody OrderCreateReq req) {
        return orderService.create(req);
    }
}
"#
    }

    #[test]
    fn extracts_spring_routes_and_fields() {
        let facts = extract_file(
            "src/main/java/com/shop/order/OrderController.java",
            "java",
            java_controller(),
            &SemanticConfig::default(),
        );
        let routes: Vec<_> = facts
            .iter()
            .filter_map(|fact| match &fact.payload {
                FactPayload::Route(route) if !route.class_level => Some(route),
                _ => None,
            })
            .collect();
        assert_eq!(routes.len(), 2);
        assert!(routes.iter().all(|route| route.owner == "OrderController"));
        let get = routes
            .iter()
            .find(|route| route.method == "get")
            .expect("get route");
        assert_eq!(get.paths, vec!["/{id}".to_string()]);
        assert_eq!(get.http_methods, vec!["GET".to_string()]);
        let create = routes
            .iter()
            .find(|route| route.method == "create")
            .expect("create route");
        assert_eq!(create.paths, vec!["/create".to_string()]);
        assert_eq!(create.http_methods, vec!["POST".to_string()]);
        let fields: Vec<_> = facts
            .iter()
            .filter_map(|fact| match &fact.payload {
                FactPayload::Field(field) => Some(field),
                _ => None,
            })
            .collect();
        assert!(fields.iter().any(|field| field.name == "orderService"));
    }

    #[test]
    fn class_level_route_is_kept_separate() {
        let facts = extract_file(
            "OrderController.java",
            "java",
            java_controller(),
            &SemanticConfig::default(),
        );
        let class_route = facts
            .iter()
            .filter_map(|fact| match &fact.payload {
                FactPayload::Route(route) if route.class_level => Some(route),
                _ => None,
            })
            .next()
            .expect("class route");
        assert_eq!(class_route.paths, vec!["/order".to_string()]);
        assert!(class_route.http_methods.is_empty());
    }

    #[test]
    fn extracts_dto_fields_with_required_flags() {
        let source = r#"
package com.shop.order;
public class OrderCreateReq {
    @NotNull
    private String sku;
    private Integer quantity;
    @JsonProperty("item_id")
    private Long itemId;
}
"#;
        let facts = extract_file(
            "OrderCreateReq.java",
            "java",
            source,
            &SemanticConfig::default(),
        );
        let fields: Vec<_> = facts
            .iter()
            .filter_map(|fact| match &fact.payload {
                FactPayload::Field(field) => Some(field),
                _ => None,
            })
            .collect();
        let sku = fields
            .iter()
            .find(|field| field.name == "sku")
            .expect("sku");
        assert!(sku.required);
        let quantity = fields
            .iter()
            .find(|field| field.name == "quantity")
            .expect("quantity");
        assert!(!quantity.required);
        let item = fields
            .iter()
            .find(|field| field.name == "itemId")
            .expect("itemId");
        assert_eq!(item.serialized_name.as_deref(), Some("item_id"));
    }

    #[test]
    fn extracts_mybatis_statements_and_quoted_tables() {
        let source = r#"
<?xml version="1.0" encoding="UTF-8"?>
<mapper namespace="com.shop.order.OrderItemMapper">
    <sql id="Base_Column_List">id, category_id, status</sql>
    <resultMap id="BaseResultMap" type="com.shop.order.OrderItem">
        <id column="id" property="id"/>
    </resultMap>
    <select id="countUsedOrders" resultType="int">
        SELECT COUNT(1)
        FROM `orders` `o`
        WHERE `o`.`status` = 2
    </select>
    <update id="updateStatus">
        UPDATE order_item SET status = #{status} WHERE id = #{id}
    </update>
    <insert id="insertBatch">
        INSERT INTO [dbo].[order_item] (id, status) VALUES (#{id}, #{status})
        <include refid="Base_Column_List"/>
    </insert>
</mapper>
"#;
        let facts = extract_file(
            "src/main/resources/mapper/OrderItemMapper.xml",
            "xml",
            source,
            &SemanticConfig::default(),
        );
        let statements: Vec<_> = facts
            .iter()
            .filter_map(|fact| match &fact.payload {
                FactPayload::SqlStatement(statement) => Some(statement),
                _ => None,
            })
            .collect();
        assert_eq!(statements.len(), 3);
        let count = statements
            .iter()
            .find(|statement| statement.id == "countUsedOrders")
            .expect("count statement");
        assert_eq!(count.operation, "select");
        let insert = statements
            .iter()
            .find(|statement| statement.id == "insertBatch")
            .expect("insert statement");
        assert_eq!(insert.include_refs, vec!["Base_Column_List".to_string()]);

        let refs: Vec<_> = facts
            .iter()
            .filter_map(|fact| match &fact.payload {
                FactPayload::TableRef(reference) => Some(reference),
                _ => None,
            })
            .collect();
        assert!(
            refs.iter()
                .any(|reference| reference.table == "orders" && reference.access == "read")
        );
        assert!(
            refs.iter()
                .any(|reference| reference.table == "order_item" && reference.access == "write")
        );
    }

    #[test]
    fn backtick_and_bracket_tables_normalize_to_one_node() {
        let source = r#"
<mapper namespace="x.Y">
    <select id="a">SELECT * FROM `orders` o</select>
    <select id="b">SELECT * FROM [orders] o</select>
    <select id="c">SELECT * FROM "orders" o</select>
</mapper>
"#;
        let facts = extract_file("Y.xml", "xml", source, &SemanticConfig::default());
        let tables: Vec<_> = facts
            .iter()
            .filter_map(|fact| match &fact.payload {
                FactPayload::TableRef(reference) => Some(reference.table.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(tables, vec!["orders", "orders", "orders"]);
    }

    #[test]
    fn extracts_typescript_interfaces_and_requests() {
        let source = r#"
export interface OrderRespVO extends BaseVO {
  id: number
  status?: string
  items: OrderItemVO[]
}

export function loadOrder(id: number) {
  return request<OrderRespVO>(`/order/${id}`)
}

export function updateOrder(data: OrderCreateReq) {
  return axios.post<CommonResult<void>>('/order/create', data)
}
"#;
        let facts = extract_file(
            "web/src/api/order.ts",
            "typescript",
            source,
            &SemanticConfig::default(),
        );
        let types: Vec<_> = facts
            .iter()
            .filter_map(|fact| match &fact.payload {
                FactPayload::Type(item) => Some(item),
                _ => None,
            })
            .collect();
        assert!(types.iter().any(
            |item| item.name == "OrderRespVO" && item.super_types == vec!["BaseVO".to_string()]
        ));
        let fields: Vec<_> = facts
            .iter()
            .filter_map(|fact| match &fact.payload {
                FactPayload::Field(field) => Some(field),
                _ => None,
            })
            .collect();
        assert!(
            fields
                .iter()
                .any(|field| field.name == "status" && !field.required)
        );
        assert!(
            fields
                .iter()
                .any(|field| field.name == "items" && field.type_name == "OrderItemVO[]")
        );
        let calls: Vec<_> = facts
            .iter()
            .filter_map(|fact| match &fact.payload {
                FactPayload::HttpCall(call) => Some(call),
                _ => None,
            })
            .collect();
        assert!(calls.iter().any(|call| call.url == "/order/${id}"
            && call.response_type.as_deref() == Some("OrderRespVO")));
        assert!(
            calls
                .iter()
                .any(|call| call.url == "/order/create"
                    && call.http_method.as_deref() == Some("POST"))
        );
    }

    #[test]
    fn extracts_vue_template_fields() {
        let source = r#"
<template>
  <el-table :data="rows">
    <el-table-column prop="status" />
    <el-input v-model="form.sku" />
    <span>{{ row.quantity }}</span>
  </el-table>
</template>
"#;
        let facts = extract_file(
            "web/src/views/order/List.vue",
            "vue",
            source,
            &SemanticConfig::default(),
        );
        let ui: Vec<_> = facts
            .iter()
            .filter_map(|fact| match &fact.payload {
                FactPayload::UiField(field) => Some(field),
                _ => None,
            })
            .collect();
        assert!(ui.iter().any(|field| field.path == "form.sku"));
        assert!(ui.iter().any(|field| field.path == "status"));
    }

    #[test]
    fn extraction_is_deterministic() {
        let first = extract_file(
            "A.java",
            "java",
            java_controller(),
            &SemanticConfig::default(),
        );
        let second = extract_file(
            "A.java",
            "java",
            java_controller(),
            &SemanticConfig::default(),
        );
        assert_eq!(first, second);
        assert!(
            first
                .iter()
                .all(|fact| fact.confidence != Confidence::Heuristic)
        );
    }

    #[test]
    fn fact_cap_truncates_without_failing() {
        let config = SemanticConfig {
            max_facts_per_file: 2,
            ..SemanticConfig::default()
        };
        let facts = extract_file("A.java", "java", java_controller(), &config);
        assert_eq!(facts.len(), 2);
    }

    #[test]
    fn graph_snapshot_round_trips_without_loss() {
        let facts = extract_file(
            "OrderController.java",
            "java",
            java_controller(),
            &SemanticConfig::default(),
        );
        let graph = resolve(&facts, &SemanticConfig::default());
        let snapshot = graph.to_snapshot();
        assert_eq!(
            snapshot.schema_version,
            cce_types::CONTRACT_GRAPH_SCHEMA_VERSION
        );
        let restored = ContractGraph::from_snapshot(snapshot).expect("snapshot is readable");
        assert_eq!(restored.nodes, graph.nodes);
        assert_eq!(restored.edges, graph.edges);
        assert_eq!(restored.unresolved, graph.unresolved);
    }

    #[test]
    fn graph_snapshot_from_another_schema_is_rejected() {
        let snapshot = cce_types::ContractGraphSnapshot {
            schema_version: cce_types::CONTRACT_GRAPH_SCHEMA_VERSION + 1,
            ..Default::default()
        };
        let error = ContractGraph::from_snapshot(snapshot).expect_err("future schema must fail");
        assert!(error.to_string().contains("schema"));
    }
}
