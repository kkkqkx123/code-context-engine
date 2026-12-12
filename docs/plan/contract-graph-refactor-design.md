# 契约图重构设计：从符号关系快照到异构图快照

## 结论

要引入"跨层契约影响分析"（HTTP 路由、DTO 字段、MyBatis XML、物理表、MQ/缓存/定时任务等），CCE 当前缺少的不是某个抽取器，而是三个模型维度：

- **图模型**只有代码符号一种节点，边类型封闭且无属性、无证据、无置信度；
- **流水线**只有"文件内解析 + 符号级跨文件解析"，没有项目级语义解析阶段；
- **索引**只面向当前工作区，没有版本与变更集，增量失效也只按文件哈希。

因此不新增旁路服务、不新增平行图库、不新增 `contract_*` 平行表。唯一正确的做法是把现有的关系快照本身升级为**异构图快照**，让现有调用图成为它的一个子集，并在主流水线中补齐"语义事实 → 项目级解析"阶段。

本设计不保留兼容层，不为旧模型提供双写或降级分支。

## 现状与根因

| 现状 | 证据 | 根因 |
| --- | --- | --- |
| 节点只有语法实体 | `EntityKind` 覆盖类/函数/字段/模板等，没有路由、表、DTO、事件 | 图模型假设"节点=代码符号" |
| 边类型封闭 | `RelationType` 四个域，`FromStr` 未知即错 | 边模型假设"关系=代码关系" |
| 边无属性 | `ResolvedRelation` 无 confidence/evidence/attrs | 边只服务于调用链查询 |
| 插件关系被压平 | 未知类型降级为 `DirectCall`，metadata 丢弃 | 插件契约复用了代码关系枚举 |
| 插件符号无类型 | 只插入符号表，无 kind/属性 | 符号表只解决"能不能解析到" |
| 无项目级语义阶段 | 关系构建只有文件内 + 符号表两阶段 | 流水线假设"语义=符号" |
| 无版本源 | 全仓无 Git 依赖，scanner 只读工作区 | 索引假设"只有一个当前版本" |
| 增量按文件失效 | 文件哈希 + delta，不处理 include/继承/网关等非局部依赖 | 失效模型假设"变更影响本文件" |
| 存储是符号关系表 | 无 attrs/evidence 列，无发现项域 | 存储 schema 与旧模型绑定 |
| ID 不稳定 | 顺序分配的 `EntityId` 与 synthetic ID | 没有跨构建的稳定键 |

## 目标与非目标

**目标**

- 同一张图同时承载代码符号与系统契约节点，支持确定性遍历与影响面查询。
- 索引产物可解释：每条边都有来源、置信度与证据。
- 支持 base/head 两个版本的构建与差分，支撑改前决策与改后门禁。
- 增量更新按语义依赖闭包失效，而不是只按文件。
- 单仓与多仓使用同一套模型，不引入独立进程。

**非目标**

- 不做全语言、全框架的语义覆盖；首批只做 Spring MVC、MyBatis(-Plus)、TS/Vue 调用与 DTO。
- 不承诺编译器级精度；启发式结论必须显式标注置信度。
- 不把项目级分析下放给 Lua 插件；插件只扩展每文件事实。
- 不引入外部命令、外部索引进程或第二套扫描器。

## 总体架构

```text
scan(SourceProvider) ─► parse(tree-sitter)
                           │
                           ├─ 内置 SemanticFact 抽取（Spring/MyBatis/TS）
                           └─ FactExtract 插件（可选，每文件）
                           │
                    facts spool（按 blob_oid + extractor_version 缓存）
                           │
              符号解析完成（现有两阶段，保持）
                           │
              ProjectSemanticResolver
                 ├─ 局部绑定：Mapper↔XML、DTO 字段、泛型实参
                 ├─ 项目闭包：继承、XML include、路由表、网关重写
                 └─ 跨语言 join：HTTP↔route、DTO↔TS、事件↔消费者
                           │
              GraphBuilder（与现有关系构建共用 sink）
                           │
              GraphSnapshotPublisher（epoch + delta，原子发布）
                           │
        ┌──────────────────┼───────────────────┬──────────────┐
        ▼                  ▼                   ▼              ▼
   GraphView 查询      AnalysisEngine      REST / MCP      导出/前端
   (traversal)         (rules + findings)  (brief/diff/…)
```

关键原则：**事实是文件级的，解析是项目级的，发布是快照级的**。三者都不能塞进插件或查询期。

## 图模型

### 节点标识

节点使用命名空间化的稳定键，而不是顺序 ID：

| 命名空间 | 规范键示例 | 说明 |
| --- | --- | --- |
| `sym` | `java:com.foo.OrderService#save(Order)` | 现有符号，`subtype` 承接 `EntityKind` |
| `file` | `repo:backend/src/main/java/...` | 文件节点 |
| `http` | `GET:/order/{id}` | 后端端点 |
| `dto` | `java:com.foo.OrderRespVO` | 契约类型 |
| `table` | `order_item` | 物理表/视图 |
| `column` | `order_item.category_id` | 列（按需生成） |
| `mapper` | `xml:OrderItemMapper` | Mapper 文件/接口 |
| `sql` | `OrderItemMapper.countByCategory` | 语句 |
| `mq` | `order:created` | Topic:Tag |
| `cache` | `order:detail` | 归一后的 Key |
| `lock` / `perm` / `config` | 对应通道键 | 隐式通道 |

稳定键必须**与构建顺序、文件位置变化无关**；重命名文件不应改变表/路由节点的键，只改变其 `file` 归属。

### 节点结构

节点包含：稳定 ID、kind、subtype、名称、所属文件、源码跨度、父节点、属性表。属性表承载框架信息（HTTP 方法、注解参数、字段类型、必填、序列化名、表别名等），不参与索引键。

### 边类型

边类型使用**带域前缀的开放字符串 + schema 校验**，而不是继续扩展封闭枚举：

| 域 | 典型边 |
| --- | --- |
| `call.*` | 现有调用/依赖/结构关系（由 `RelationType` 投影） |
| `http.*` | `calls_http`、`handled_by`、`returns_dto`、`accepts_dto` |
| `sql.*` | `binds_xml`、`manages_entity`、`reads_table`、`writes_table`、`locks_table`、`includes_sql` |
| `dto.*` | `extends_dto`、`has_field`、`maps_to`、`converts_to` |
| `mq.*` | `publishes`、`consumes`、`dead_letters` |
| `cache.*` | `caches`、`evicts`、`reads_cache`、`writes_cache` |
| `aop.*` | `advises`、`pointcut_on` |
| `ui.*` | `renders`、`uses_store`、`guards_permission` |
| `plugin.*` | 第三方扩展关系，必须带 schema 版本 |

`RelationType` 保留为 `call.*` 域的强类型视图，供调用链、继承、导出等既有查询使用；不再承担框架语义。未知插件边禁止降级为 `DirectCall`，必须拒绝或落 `plugin.<kind>` 并告警。

### 置信度与证据

每条边至少包含：

- `confidence`：`extracted`（语法可判定）、`inferred`（规则明确但需上下文）、`heuristic`（命名/路径约定）；
- `evidence`：文件 + 方法/符号 + 可选 SQL id/网关链路；
- `attrs`：域内附加信息。

规则层与接口层据此分层：确定性断链才允许阻断，启发式结论只提示。

## 语义事实层

### 事实分类

| 事实 | 关键内容 |
| --- | --- |
| `RouteFact` | 类/方法、HTTP 方法、路径数组、组合注解、context-path 归属 |
| `TypeFact` | 类/接口/record、泛型参数、父类型、注解 |
| `FieldFact` | 字段名、类型、泛型实参、必填、序列化名、持久化标记 |
| `MapperFact` | namespace、语句 id、读写锁类别、结果映射、include 引用 |
| `TableRefFact` | 语句级读写表、限定名、别名 |
| `ChannelFact` | 事件、MQ Topic/Tag、缓存 Key、锁、权限码、AOP 切点 |
| `HttpCallFact` | 前端调用、URL 字面量/常量、响应泛型、封装函数 |
| `ConfigFact` | 网关重写、context-path、表前缀、迁移目录 |

事实是文件级、不可变、可缓存的；不包含跨文件结论。

### 缓存与确定性

事实缓存键为 `(blob_oid, extractor_version, language)`，与工作区路径无关。这样同一文件在 base/head 两个版本、不同的仓库根下都能复用。抽取器必须满足：同一输入、同一版本，输出逐字节一致；不允许把 HashMap 迭代顺序带入事实顺序。

### 内置抽取范围

首批覆盖：

- Spring MVC：`@RequestMapping` 及组合元注解、数组路径、类级与方法级拼接、`context-path`；
- MyBatis / MyBatis-Plus：statement 类别、resultMap、`<sql>`/`<include>`、泛型 Mapper 实体、表前缀；
- JPA：`@Table/@Column/@Entity`（只取契约所需部分）；
- MQ / 缓存 / 锁 / 权限 / AOP：注解与字面量；
- TS/Vue：接口/类型、`Omit/Pick/&`、请求泛型、模板字段访问。

未覆盖的框架通过 `FactExtract` 插件补充，而不是在核心里堆正则。

## 项目级语义解析

### 阶段划分

1. **局部绑定**：Mapper 接口 ↔ XML、DTO 字段与父类型、语句与表引用、前端调用与导出符号。只依赖文件内与同目录信息。
2. **项目闭包**：继承与泛型展开、XML include 展开、路由表拼装、网关重写候选、表前缀归一、DTO 家族闭包。
3. **跨语言/跨仓 join**：HTTP 调用 ↔ 路由、响应 DTO ↔ TS 类型、事件发布 ↔ 消费者、前端 Store ↔ 后端契约。
4. **产物写出**：向统一 GraphBuilder 输出节点与边，由快照发布器原子发布。

### 未解析处理

与现有插件关系"静默丢弃"不同，契约解析必须保留 `unresolved` 边并记录原因（缺 XML、缺类型、动态路径、超出深度）。分析层把未解析项作为盲区输出，而不是当作"没有影响"。

### 深度与预算

闭包深度必须有上限（继承、include、嵌套类型、重写跳数各自独立配置），达到上限时输出"截断"标记。禁止用无限递归换取召回。

## 存储与快照

### 表结构

将现有 `relation_snapshot_*` 泛化为 `graph_snapshot_*`：

| 表 | 关键列 |
| --- | --- |
| `graph_snapshot_nodes` | project、epoch、stable_id、kind、subtype、name、file_id、parent_id、span、attrs、shard_id |
| `graph_snapshot_edges` | project、epoch、from、to、kind、confidence、evidence、span、attrs、shard_id |
| `graph_snapshot_files` | 文件、repo、语言、内容哈希、blob_oid |
| `graph_snapshot_deltas` | base/epoch、增量数据、大小 |
| `graph_snapshot_manifests` | epoch 状态、校验信息、生成时间 |
| `semantic_facts` | blob_oid、extractor_version、file、kind、payload、span |
| `semantic_dependencies` | 事实/文件 → 依赖对象（用于闭包失效） |
| `findings` | rule_id、stable_id、severity、confidence、evidence、epoch |
| `finding_acks` | rule_id、stable_id、证据哈希、确认人/时间 |

`stable_id` 非空且唯一；节点内部自增 ID 只用于连接，不对外暴露。

### 分片与增量

沿用现有分片与 delta 机制，但分片维度从"实体/关系"扩展为"节点域 + 文件"。图查询走目录路由，不装载全图；冷启动只加载目录与按需分片。

### 发布

节点、边、发现项必须同一 epoch 发布。发布前的 prepare/activate 语义保持不变；查询侧只能看到完整世代。

## 增量与版本

### 语义依赖闭包

解析阶段同时产出语义依赖：

- XML `<sql>` 片段 → include 它的语句与 Mapper；
- 基类/接口 → 子类型与实现；
- 网关规则 → 受影响的调用候选；
- DTO → 依赖它的前端类型与 api client；
- 表 → 读写它的语句与方法。

文件变化时：变更事实 → 反向闭包 → 脏文件集 → 子图重算 → delta 发布。禁止用"全量重扫"兜底。

### 版本源

源码读取统一通过 `SourceProvider`：工作区、Git 版本、补丁基线。Git 访问在进程内完成，不调用外部命令。

### 双版本构建

差分分析需要 base/head 两份图。实现方式：

- 事实按 `blob_oid` 缓存，base 版本只解析变更文件与受影响闭包；
- 图快照按 epoch 保存，差分时同时持有两个 `GraphView`；
- 变更集提供 hunk 与有效增删，规则据此判断"真的删了/只是移动/只改注释"。

## 分析引擎

### 查询外观

`GraphView` 提供确定性遍历：按节点键、按边域、按方向、按深度、按置信度过滤；禁止在规则里直接访问存储或全图 map。

### 规则注册

规则以 Rust 类型注册，按域分组（契约、SQL、异步通道、前端漂移、权限、AOP）。每条规则声明：输入边域、严重级别、置信度要求、依赖的闭包、输出模板、忽略条件。规则注册表在编译期固定，避免动态加载任意代码。

### 发现项生命周期

发现项以 `(rule_id, stable_id, 证据哈希)` 为键，跨 epoch 稳定。确认（ack）单独存储，输出区分"待处理/已确认/已豁免"。严重级别分层与现有原则一致：确定性断链才可阻断，启发式只提示。

## 插件边界

- 新增 `FactExtract` 能力：每文件、有 schema、输出事实（kind、span、payload、confidence），由宿主校验并入库。
- `PluginSymbol` 增加 kind、attrs、stable_id，允许注册为图节点；不再只进符号表。
- 项目级解析不开放给 Lua：Lua 无文件系统、有超时与内存上限，无法承担闭包与跨仓。
- 第三方若要扩展项目级分析，只能以进程内原生插件实现，通过宿主提供的只读图访问器读取快照；禁止整图序列化传递。
- 插件失败只影响该文件事实，不中断索引；未知关系类型不得降级。

## 对外接口

| 层 | 能力 |
| --- | --- |
| 图查询 | 节点邻域、路径、影响面、按域过滤；现有 entity/file impact 作为投影保留 |
| 分析 | 改前决策、改后差分、全库体检、写手查询、孤儿路由、DTO 漂移 |
| REST | 项目级图查询与分析接口，统一响应结构 |
| MCP | 只读分析工具默认暴露；确认类写操作需显式开启 |
| CLI | 图查询与分析子命令，支持 JSON 输出 |

接口层只做投影，不承载解析逻辑；新增工具必须登记能力表并同步一致性测试。

## 配置

新增语义与分析配置段，与现有关系、插件配置同级：

- 语义解析：启用的框架、闭包深度、未解析策略、表前缀、迁移目录；
- 分析：规则开关、严重级别覆盖、阻断策略、ack 文件；
- 工作区：仓库别名、根路径、类型、网关配置位置；
- 插件：`fact_extract` 能力声明与文件/语言过滤。

所有配置支持项目级覆盖；默认值必须零配置可用。

## 不变量

1. 同一输入、同一配置，节点键、边集合、发现项集合必须完全一致。
2. 快照发布原子；查询不可见半成品。
3. 索引预算有界：节点/边按域分片，属性按需加载，目录路由不得线性膨胀。
4. 插件隔离：失败降级、超时熔断、未知类型拒绝。
5. 存储后端对称：SQLite 与 PostgreSQL 行为一致；向量/全文/元数据继续按枚举分派。
6. 不使用 `unwrap`；`unsafe` 与动态分派按仓库规约登记。
7. 代码注释不引用计划编号；本文档编号只存在于文档。

## 迁移与删除

- 删除插件关系的未知类型降级。
- 删除"节点只能是符号"的假设与相关特判。
- 删除按文件截断关系的静默上限，改为按域限额 + 诊断计数。
- 迁移 `relation_snapshot_*` 到 `graph_snapshot_*`，同步更新导出、冷启动、热更新、compaction、图查询与前端消费。
- 删除任何平行契约表或平行图索引的实现。

## 性能与容量

- 事实层按 blob 缓存，避免 base/head 重复解析。
- 图节点量预计上升一个数量级（列、语句、字段），必须分片并延迟物化。
- 解析阶段以流式写出为主，禁止在内存中聚合全图后再写。
- 分析查询只走目录 + 邻接分片，不触发全图装载。

## 风险

| 风险 | 影响 | 应对 |
| --- | --- | --- |
| 异构图导致节点膨胀 | 内存与查询回归 | 按域分片、按需属性、列节点延迟生成 |
| 解析闭包过深 | 构建变慢 | 每类闭包独立上限 + 截断标记 |
| 启发式规则误报 | 门禁被卸载 | 置信度分层 + 确认机制 + 只阻断确定性结论 |
| 插件事实质量参差 | 噪声 | schema 校验 + 采样比对 + 可禁用 |
| 双版本构建成本 | 差分歧义 | blob 级事实缓存 + 只解析变更闭包 |
| 存储迁移面大 | 回归风险 | 一次性切换，保留端到端等价性测试 |

## 验收

1. 同一张图同时存在符号、路由、表、DTO、事件、缓存节点；现有调用链、继承、影响面测试全部通过。
2. XML 片段变更只重算 include 闭包；delta 不含无关节点。
3. 同一仓两个版本构建的差分结果，与分别全量构建后比较一致。
4. 移除全部插件后，内置 Spring/MyBatis/TS 抽取结果不变。
5. 未知插件边不再产生假调用边。
6. 发现项在重建后仍可定位，确认状态不丢失。
7. 大型仓的索引峰值与查询 p95 不超过既定预算。
8. SQLite 与 PostgreSQL 的图查询结果逐项一致。

## 分阶段总览

详细改动清单、交付物与退出条件见 `docs/plan/contract-graph-refactor-tasks.md`。阶段划分遵循一条硬约束：**每个阶段结束时仓库必须可编译、可索引、可查询；不允许长期停留在"新旧两套图并存"的中间状态。**
