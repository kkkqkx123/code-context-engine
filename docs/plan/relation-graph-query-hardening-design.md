# 关系图查询收口与正确性加固方案

## 基线与约束

本方案基于提交 `1607346`（`update query api 2`）的逐文件源码核对编写。仓库内 `query-api-convergence-plan.md` 与 `query-api-contract-remediation.md` 已完成的部分收敛（错误信封、方向词表归一、`to_wire_graph` 下沉、`domains` 白名单校验、MCP `graph_ego` 复用 wire DTO、稳定 ID 作为查询种子）不再重复；本文只处理当前源码中仍然存在的结构性与正确性问题。

遵循根目录 `AGENTS.md`：

- **无向后兼容**：允许直接变更字段、类型、默认值、端点与存储表结构，不保留兼容别名、双写字段或降级开关；全部仓库内消费方（含独立 workspace `cce-desktop`、`frontend`、`cce-client`、`cce-cli`、`cce-mcp`）同步修改。
- **文档与语言**：本文档使用简体中文，以自然语言和表格描述，不粘贴完整代码；代码、配置与代码注释使用英文；代码注释只描述意图，不出现任何外部计划或阶段标识。
- **安全与类型**：不新增 `unsafe` 与 `dyn` 分发，测试断言使用 `expect`，后端分发沿用枚举；已有 `dyn` 若未消除必须登记在 `docs/archive/dynamic.md`。
- **数据源口径**：以源码为唯一真源；`docs/app/server/07-graph.md` 由脚本生成，优先于手工维护的 `docs/app/api/graph.md`。

本方案的每一个决策点均给出**最终决策**，不保留待选分支、不设"后续再定"项。

---

## 一、过滤模型与查询语义

### 决策点总览

| 编号 | 决策点 | 最终决策 |
|---|---|---|
| D1 | 过滤判定位置 | 统一到遍历入口的单一 `RelationGraphFilter`，删除服务层只判 `domains` 的 `relation_passes_filter` 与物化后的二次类型过滤 |
| D2 | `relation_types` 解析 | 按 `RelationType` 枚举严格反序列化，非法值返回 `INVALID_REQUEST`，禁止拼接 JSON 字符串解析 |
| D3 | 域与类型组合 | 交集语义（AND）：`domains` 与 `relation_types` 同时生效，均与 `include_external` 一起在遍历期判定 |
| D4 | 路径查询双分支 | 删除 `find_path_filtered` 的双分支，统一走 `CallChainTraverser` 的单一过滤配置 |
| D5 | `truncated` 判定 | 仅由节点分页是否丢弃节点决定，不再把整节点集 `total_edges` 混入 |
| D6 | `cycles` 总量字段 | `total_cycles` 更名为 `returned_cycles`，删除 `limit + 1` 的探测下界，环检测明确为有界探测 |
| D7 | `export` 排序与过滤 | 先过滤、再按过滤后图的入度+出度选 hub、`limit` 作用于最终节点集 |

### 详细决策与理由

**D1 — 最终决策：过滤只在遍历入口判定一次。** 在 `cce-types` 定义 `RelationGraphFilter`（`domains: Vec<String>`、`relation_types: Vec<RelationType>`、`include_external: bool`），由 `cce-orchestrator::query::graph::model::GraphFilter` 直接复用；`GraphService::relation_passes_filter`、`CallChainTraverser::relation_passes_filter`、`paginate_graph::filter.matches_edge` 三处实现合并为同一判定函数。`paginate_graph` 只负责节点分页与诱导边提取，不再对边做过滤。理由：当前 `ego`/`subgraph`/`components`/`communities` 用只检查 `domains` 的服务层函数控制遍历，`relation_types` 仅在物化后生效，导致遍历可穿越被禁类型、返回孤立节点且 `total_nodes` 虚高；统一入口后"过滤约束遍历本身"的契约对所有端点成立。涉及 `cce-orchestrator/src/query/graph/service/{service,paginate}.rs`、`cce-parser/cce-codegraph/src/query/traversal.rs`。

**D2 — 最终决策：`relation_types` 走枚举解析并校验。** HTTP 与 MCP 的逗号分隔列表逐项按 `RelationType` 的 serde 名称解析（与 `relation_type.to_string()` 互为逆），任一非法项直接返回 `INVALID_REQUEST` 并在错误信息中列出有效类型集合；删除 `find_path_filtered` 中以字符串插值后交给 `serde_json::from_str` 的转换方式。理由：既消除转义/畸形输入风险，也避免静默丢弃未知类型产生空结果。涉及 `cce-orchestrator/src/query/relation_searcher/calls.rs`、`cce-server-shared/src/services/graph.rs`、`cce-mcp/src/handler/graph_tools.rs`。

**D3 — 最终决策：`domains` 与 `relation_types` 为 AND 交集。** `TraversalConfig` 同时持有两者，`relation_types` 非空时仍执行 `domains` 检查；均空表示不过滤。理由：粗粒度域与精确类型是层级关系而非互斥替代关系，调用方组合 `domains=call&relation_types=direct_call` 应得到调用域内的直接调用。

**D4 — 最终决策：删除路径查询的双分支。** `RelationSearcher::find_path_filtered` 不再按 `relation_types` 是否为空分流到 `find_call_chain_with_types`，统一由 `CallChainTraverser` 的单一 `RelationGraphFilter` 处理；`find_call_chain_in_domains` 与 `find_call_chain_with_types` 合并为一个 `find_call_chain_filtered`。理由：消除"类型非空时域过滤被完全丢弃"的分支，使路径与邻域/分量使用同一过滤语义。

**D5 — 最终决策：`truncated` 只表达节点分页截断。** `GraphView::truncated` 与响应中的 `truncated` 统一为 `offset + nodes.len() < total_nodes`；`total_nodes` 与 `total_edges` 仍表示过滤后、分页前的真值。理由：边是当前节点页的诱导边，不独立分页；用整节点集 `total_edges > edges.len()` 判定会在仅切节点时误报 `truncated`。涉及 `cce-server-shared/src/services/graph.rs` 与各 `graph/traversal.rs` handler。

**D6 — 最终决策：环查询删除伪总量。** `GraphCyclesResponse.total_cycles` 更名为 `returned_cycles`（等于 `cycles.len()`），`truncated` 表示探测触及 `limit`；不再返回 `limit + 1` 的探测值。理由：环的全量枚举在大规模图上不可承受，服务语义明确为"有界探测"，用一个既非真值也非返回数的字段污染总量契约得不偿失；同步更新 `docs/plan/query-api-convergence-plan.md` 中"total 语义统一"的例外清单与生成文档。

**D7 — 最终决策：导出先过滤后选 hub，度数为入度+出度。** `export_full_with_options` 改为先按过滤条件筛出有效边集，再基于该边集统计每个节点的总度（入度+出度）降序排序（`limit` 截断最终节点集），同度按稳定 ID 升序保证确定性。理由：原实现只按出度排序且先截断 hub 集再过滤，过滤器严格时容易返回远少于 `limit` 的节点，且忽略被调用方的结构重要性。

---

## 二、全图查询与分片内存预算

### 决策点总览

| 编号 | 决策点 | 最终决策 |
|---|---|---|
| D8 | 全图分析内存边界 | 连通分量、社区、环、导出、中心性五类分析改读发布期预计算的"图分析快照"，禁止查询期逐片全量加载 |
| D9 | 预计算范围 | 仅预计算全关系域基础量；带非空过滤器的分析走显式预算的流式路径，超预算返回 `BUDGET_EXHAUSTED` |
| D10 | 分片遍历与 delta 链 | `for_each_entity`/`for_each_relation_group` 纳入 64 片预算校验；delta 链超过 20 强制压缩 |
| D11 | 预算错误语义 | 全图分析超预算返回 `BUDGET_EXHAUSTED`（429），不静默降级为全量内存加载 |

### 详细决策与理由

**D8 — 最终决策：引入按 `relation_epoch` 发布的图分析快照。** 在关系快照发布流水线中新增 `RelationAnalysisSnapshot`（随同一 `relation_epoch` 持久化到 SQLite `relation_analysis` 表，并在 `PublishedSnapshot` 上以 `Option<Arc<RelationAnalysisSnapshot>>` 挂载），承载：全关系域无向连通分量、每实体加权度、确定性社区基础划分（默认参数）、有界候选环集合（按最短环优先，上限可配置，默认 5000）。`GraphService` 的 `components`/`communities`/`cycles`/`export`/`compute_metrics` 在无过滤或仅 `include_external=false` 时直接读取该快照投影，不再遍历分片。理由：50,000 文件档约 178 个分片、LRU 仅 4 片，当前 `for_each_entity`/`for_each_relation_group` 逐片加载并在回调中物化全图，实际上抵消了分片目录带来的查询期内存上界；预计算把全图扫描成本从"每次查询"移到"每次发布"，查询期成本与项目规模解耦。涉及 `cce-codegraph/src/index/{snapshot_index.rs, graph_metrics.rs, communities.rs}`、`cce-server-shared/src/runtime/relation_runtime.rs`、`cce-server-shared/src/services/graph.rs`、`cce-storage-metadb-sqlite/src/schema/tables/relation_tables.rs`。

**D9 — 最终决策：带过滤器的全图分析采用显式预算流式路径。** 当 `domains` 或 `relation_types` 非空时，从分析快照无法直接投影，改为按分片顺序流式扫描并受"最大装载分片数（沿用 `ShardQueryConfig::shard_query_shards`，默认 64）"与"最大中间节点/边数"双重预算约束；任一预算耗尽立即返回 `BUDGET_EXHAUSTED` 并说明实际约束，不尝试全量加载。理由：保留按域分析能力的同时保证内存有硬上界；大项目上需要全关系域精确社区/环分析时，通过配置提高发布期预计算参数，而不是放任单次请求拖垮进程。

**D10 — 最终决策：统一分片预算校验与 delta 链硬约束。** 修改 `RelationSnapshotIndex::for_each_entity` 与 `for_each_relation_group` 的 `Sharded` 分支，统一走 `ShardedSnapshotIndex::load_shards` 的预算检查，不允许逐片绕过；`LayeredSnapshotIndex::with_deltas` 在链长超过 `LAYERED_CHAIN_COMPACTION_THRESHOLD`（20）时由仅告警改为发布前拒绝并触发压缩。理由：预算保护必须覆盖全部访问路径；无界 delta 链会使每次查询叠加多层合并成本，必须作为一致性约束而非提示。

**D11 — 最终决策：预算不足是显式错误，不是降级。** `BUDGET_EXHAUSTED` 沿用已统一的 429 映射，附带当前预算与超限维度（分片数或实体/边数）；客户端可通过提高配置或使用预计算视图重试。不新增"返回部分结果并标记 truncated"的降级模式。理由：部分分量/部分环在语义上会误导影响判断，显式失败优于静默不完整。

---

## 三、双图模型与身份体系统一

### 决策点总览

| 编号 | 决策点 | 最终决策 |
|---|---|---|
| D12 | 符号节点身份 | 以 `sym_<sha256>` 为符号节点唯一外部规范 ID；契约图符号节点统一由 `StableSymbolKey` 生成同形态 ID |
| D13 | 置信度语义 | 删除查询模型的 `Confidence`，统一使用 `cce_types::types::graph::Confidence`（`extracted`/`inferred`/`heuristic`），外部性只由 `is_external` 表达 |
| D14 | 图领域模型 | 以 `cce_types::types::graph` 为唯一图模型，合并查询专用字段与容器类型，删除 `query/graph/model.rs` 的重复定义 |
| D15 | 跨图联查 | 新增 `graph/trace` 端点及同名 MCP/CLI 命令，由服务层完成契约节点到符号图的桥接 |

### 详细决策与理由

**D12 — 最终决策：符号身份统一为 `sym_<sha256>`，外部身份统一为 `xsym_<sha256>`。** `StableSymbolKey::stable_id` 的内容摘要格式（文件、作用域名、实体种类、重载判别式）是跨代稳定且定长的，保留为唯一规范符号 ID；`NodeId::symbol` 的可变长 `sym:<path>::<scoped_name>` 降级为内部构造键，不再出现在对外 `id` 中。契约图解析（`cce-contract`）在生成符号节点时，用同一 `StableSymbolKey` 四元组计算 `sym_<sha256>`（缺失的重载判别式取空串、种类缺省取契约符号类型），使符号图与契约图对同一源码符号产生相同 ID；外部契约节点沿用 `external::<name>` 命名空间，符号图外部节点保持 `xsym_<sha256>`，两类外部节点均标记 `kind=external` 并在 `is_external` 上统一表达边界。理由：消除两套 ID 体系造成的联查断裂，同时保留定长、跨重建稳定、不受路径长度限制的优良特性。涉及 `cce-types/src/types/relation/canonical.rs`、`cce-types/src/types/graph.rs`、`cce-contract/src/resolve.rs`、`cce-orchestrator/src/query/graph/service/builder.rs`。

**D13 — 最终决策：置信度只表达证据强度。** 删除 `cce-orchestrator::query::model::Confidence` 及其 `EXTRACTED/INFERRED/EXTERNAL` 枚举，全链路改用 `cce_types::types::graph::Confidence`（`Heuristic`/`Inferred`/`Extracted`，wire 统一 `snake_case`）。`ResolvedRelation::is_external` 映射到 `GraphEdge.is_external`，不再映射为置信度；原 `EXTERNAL` 边的置信度按其实际解析证据取 `Extracted` 或 `Inferred`。社区权重缩放（原 `confidence_scale`）对应调整为 `Extracted=1.0`、`Inferred=0.5`、`Heuristic=0.5`，外部边权重由 `is_external` 单独衰减。理由：证据强度与项目边界是正交维度，把"指向项目外"混入置信度会让社区/排序把外部依赖误判为弱证据，也使契约图与符号图的 `confidence` 无法互通。同步更新 `cce-api` DTO 注释（原注释误称小写却输出大写）与 CLI 打印。

**D14 — 最终决策：单一领域图模型。** 在 `cce_types::types::graph` 中补齐 `GraphEdge` 的查询字段（`call_context`、`is_external`、`weight`、`cfg_condition`、`callsite`、`edge_id`）以及 `SubGraph`、`PagedSubGraph`、`GraphFilter`、`GraphPagination`、`PagedComponents`、`DetailedCommunity` 等查询容器；删除 `cce-orchestrator::query::graph::model.rs` 中的重复结构定义与 `confidence_of`（其语义由 `ResolvedRelation` 到 `cce_types` 关系的投影统一提供），`cce-api::models::graph` 直接映射 `cce_types` 模型。`PagedComponents` 的成员类型由 `EntityId` 改为稳定 ID 字符串，消除服务层逐个反查的转换代码。理由：符号图、契约图、HTTP/MCP wire 共用一套节点-边契约，避免字段漂移和重复转换。

**D15 — 最终决策：服务层提供跨图桥接端点。** 新增 `GET /api/project/{project_id}/graph/trace`（参数 `node` 接受契约节点 ID 或符号种子、`depth`、`domains`、`include_external`），输出"契约节点 → 处理符号 → 调用/依赖路径"的统一节点-边序列；MCP 增加 `graph_trace`，CLI 增加 `graph trace --node`。桥接规则：契约边的 `evidence.symbol` 优先映射到 `sym_<sha256>`，缺失时按契约节点 `attrs` 中的文件路径与符号名构造 `StableSymbolKey` 再映射；桥接失败记录为 `unresolved` 而非静默断链。理由：跨图联查是契约图的核心价值，放在服务层才能复用同一快照与 epoch，避免客户端拼接两个不保证同代的结果。

---

## 四、契约图存储与查询粒度

### 决策点总览

| 编号 | 决策点 | 最终决策 |
|---|---|---|
| D16 | 契约图持久化 | 规范化为节点/边/未解析三张关系表并建立索引，删除整块 JSON 列 |
| D17 | 契约图查询执行 | 按索引分页查询，移除全图常驻 `Arc<ContractGraph>`，改为有界 LRU 缓存 |
| D18 | 契约图与符号图代际 | 共用 `relation_epoch` 与同一发布状态机，不引入独立版本号 |

### 详细决策与理由

**D16 — 最终决策：契约图归一化落库，双后端同步。** 用 `contract_graph_nodes`、`contract_graph_edges`、`contract_graph_unresolved` 三张表替代 `contract_graph.nodes_json/edges_json/unresolved_json` 整块列，均带 `project_id` 与 `relation_epoch` 复合主键或索引；边表对 `(project_id, relation_epoch, from_node)` 与 `(project_id, relation_epoch, to_node)` 分别建索引，`schema_version` 保留在 manifest 或节点表校验列中。SQLite 与 PostgreSQL 两个 `MetadataStorage` 实现同步改造并共用同一契约测试。理由：整块 JSON 使任意单节点查询都要反序列化整代图，且写入时重写全部节点/边；归一化后读写与项目规模成正比且可按索引定位。涉及 `cce-storage-metadb-sqlite/src/{schema/tables/relation_tables.rs, contract.rs}`、`cce-storage-metadb-pg/src/contract.rs`、`cce-storage-common/src/metadb/contract_graph.rs`。

**D17 — 最终决策：契约图查询按索引分页 + 有界缓存。** `services/contract.rs` 的 `nodes` 按 `kind` 走索引计数与分页；`neighborhood` 的入边与出边分别走 `to_node`/`from_node` 索引，消除入边全表线性扫描；`impact` 用有界 BFS 按邻接索引逐层扩展；`unresolved` 按偏移分页。运行时缓存改为复用分片 LRU 参数的节点/邻接缓存，不再将整代 `Arc<ContractGraph>` 常驻内存。理由：与符号图查询的内存治理策略一致，避免契约图成为大项目的第二个全图常驻点。

**D18 — 最终决策：契约图与符号图共用同一代快照。** 契约图写入与关系快照发布共用 `relation_epoch` 与同一 manifest 状态迁移；`contract_graph()` 缺失仍返回 `503 SERVICE_UNAVAILABLE`（提示执行全量索引），抽取开启但无契约节点返回空页且 `total_nodes=0`，二者继续显式区分；不新增契约图独立版本号。理由：跨图桥接（D15）要求两图同代，独立版本会重新引入 epoch 对齐问题。

---

## 五、分发合规、访问面与文档同步

### 决策点总览

| 编号 | 决策点 | 最终决策 |
|---|---|---|
| D19 | `dyn` 合规 | 消除 `RelationSnapshotStore` 的 `dyn` 使用，改为泛型加枚举分发；同步清理 `docs/archive/dynamic.md` |
| D20 | MCP 图工具覆盖 | 将只读图与契约图端点全量映射到 MCP，复用共享服务层与 wire DTO |
| D21 | 输入与响应文档 | 以源码为唯一真源重写图 API 文档并刷新所有生成物 |
| D22 | 实施顺序与不做事项 | 按五个顺序步骤实施，明确不做兼容层、不做图数据库迁移、不改子模块指针 |

### 详细决策与理由

**D19 — 最终决策：消除存储边界的动态分发。** 将 `RelationSnapshotIndex::from_store_dyn` 与 `snapshot_loader.rs` 中的 `&dyn RelationSnapshotStore` 改为泛型约束 `S: RelationSnapshotStore`，在装配层（与 `VectorStore`/`FulltextStore`/`MetadataStore` 一致）用宏生成枚举分发具体后端；`docs/archive/dynamic.md` 同步修正旧目录路径，删除已消除的条目，并对仍存在的 `Arc<dyn RelationSnapshotPublisher>` 保留登记。理由：符合 `AGENTS.md` "优先确定性类型"的要求，同时让存储装配风格在三个后端间一致。

**D20 — 最终决策：MCP 补齐只读图工具。** 在 `TOOL_CAPABILITIES`（全部 `Read`）与 allow-list 中登记 `graph_path`、`graph_subgraph`、`graph_components`、`graph_communities`、`graph_export`、`graph_impact`、`graph_entity_impact`、`graph_cycles`、`graph_structural`、`graph_contract_nodes`、`graph_contract_node`、`graph_contract_impact`、`graph_contract_unresolved`、`graph_trace`，与既有 `graph_module`、`graph_ego` 一并复用 `cce-server-shared` 服务与 `to_wire_graph`；仅保持 `graph_module`、`graph_ego` 与新增确定性读工具的缓存资格，且缓存键必须包含 `relation_epoch`。理由：AI 消费方需要影响分析、环检测与契约图查询能力；共享服务层保证 HTTP 与 MCP 参数校验、默认值、错误码与响应字段不再次分叉。涉及 `cce-mcp/src/{profile.rs, handler.rs, handler/graph_tools.rs}`。

**D21 — 最终决策：文档以源码为真源全量刷新。** 重写 `docs/app/api/graph.md`：`direction` 明确仅 `in`/`out`/`both`，补齐 `communities`、`relation_types`、`entity-impact.scope`、`graph/trace`、契约表结构、`returned_cycles` 与 `truncated` 语义；修正 `confidence` 为 `snake_case`；重新生成 `docs/app/server/07-graph.md`、默认与 admission 双 OpenAPI 快照、`frontend/src/lib/api/schema.d.ts` 以及 CLI 参数对照；更新 `AGENTS.md` 关系索引描述（分片目录 + 有界 LRU + delta 链，不再写全内存 `DashMap`）与 `docs/archive/dynamic.md`。理由：消除文档与代码的契约漂移，避免调用方按不存在的方向别名或旧字段开发。

**D22 — 最终决策：五个顺序步骤与明确边界。**

1. **过滤与统计语义统一**：D1–D7，改动集中在 `cce-types`、`cce-codegraph`、`cce-orchestrator`、`cce-server-shared` 与 HTTP/MCP 入口。
2. **全图预算与预计算**：D8–D11，先落地分片预算统一与 delta 硬约束，再上线分析快照与流式预算路径。
3. **图模型与身份统一**：D12–D15，先统一 `cce-types` 模型与 ID 计算，再切契约图解析与 `graph/trace`。
4. **契约图归一化**：D16–D18，SQLite 与 PostgreSQL 双后端同步改造并迁移旧 JSON 列为新表（项目开发期不做旧列兼容，直接重建关系快照）。
5. **访问面与文档收口**：D19–D21，同步 MCP/CLI/客户端/桌面端/OpenAPI/文档，最后全量验证。

明确不做：不引入图数据库或外部图服务；不保留任何旧字段别名或双读兼容层；不在本方案内重写索引构建期的符号解析与类型推断算法；不修改任何子模块源码与 gitlink 指针；不扩大 `unsafe` 使用范围。

---

## 验证标准

| 类别 | 验证内容 |
|---|---|
| 单元测试 | 过滤交集语义与非法 `relation_types` 报错；路径在类型+域组合下的可达性；`truncated` 仅在节点分页时为真；`returned_cycles` 精确性；`export` 先过滤后按总度排序；契约图按索引分页与入边查询；`sym_<sha256>` 在符号图与契约图一致；预算超限返回 `BUDGET_EXHAUSTED` |
| 集成回归 | `cce-server/tests/http_contract.rs`、`http_entity_graph.rs`、`cce-e2e-tests` 关系回归集；SQLite 与 PostgreSQL 存储契约测试；HTTP 与 MCP 同参请求响应字段一致 |
| 性能基准 | `cce-server/benches/relation_query_matrix.rs` 与关系分片指标基准在 medium、large 两档复测冷/热 p95、查询期 RSS 与分片装载次数；大型档全图分析查询不再出现分片预算错误，查询期内存上界与目录+LRU+结果预算一致 |
| 静态与生成物 | `cargo fmt --all -- --check`、`cargo check --workspace --all-targets`、`cargo clippy --all-targets --all-features`、`cargo test --lib`；OpenAPI 双快照一致性测试、`docs/app/server/generate-api-list.py`、`tools/openapi-codegen` 生成物无差异；全仓新增代码中无 `unwrap`、`dyn`、`unsafe`，且无外部计划标识注释 |

## 风险与权衡

- **发布期预计算成本**：图分析快照增加全量索引的写路径耗时与磁盘占用；接受该代价以换取查询期内存硬上界，且预计算与符号快照同代发布，不产生额外一致性状态。
- **契约图归一化写放大**：由整块 JSON 单次写入改为逐行批量写入，需保证同一 `relation_epoch` 内事务原子性；换来按索引查询与无全图常驻内存。
- **wire 契约变更面较广**：`confidence`、`total_cycles`、符号 ID 格式变化会影响 `cce-client`、CLI、桌面端与前端类型生成；按 `AGENTS.md` 无向后兼容原则一次性同步，不留过渡期。
- **MCP 工具面扩张**：新增只读工具扩大攻击面；全部工具沿用现有 allow-list、权限表与共享服务层校验，不新增直接访问存储或索引的入口。
