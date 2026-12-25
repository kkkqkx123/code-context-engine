# 查询 API 表面收敛设计

## 背景与基线

本方案针对当前查询面（HTTP REST、MCP 工具、CLI、`cce-client`、桌面端消费方）做表面层
收敛。服务层分工已经稳定：`cce-api` 是路径与 DTO 的唯一契约源，`cce-server` 的 handler
只负责解码、校验与错误映射，`cce-server-shared` 的 service 承担业务逻辑，MCP 直调同一
service 层，`cce-client` 以统一传输管线镜像 HTTP。此分层保持不变，本方案不重构 service
内部实现。

两份先行整改计划已处理的问题不在本方案重复范围：错误码与 HTTP 状态码映射全表、
`returned` 命名统一、relation_info 类型化、提取器统一 JSON 错误、`deny_unknown_fields`
（核心 DTO）、MCP `structuredContent` 输出、MCP 与 HTTP 校验同源、FTS 的 kinds 下推、
CLI 全局项目参数修复等，均已完成。本方案只处理彼时明确延期、至今仍存在的**表面收敛**
问题：同一概念多入口、字符串词表、三种项目作用域传法、响应冗余字段、内部诊断上 wire、
数值 id 与稳定 id 双轨、MCP 独有能力无 HTTP 对应、运维端点归位与信封合规。

仓库约束与先行计划相同：开发期不做向后兼容，直接改名、改类型、删端点，不保留兼容
别名或双写字段；全部仓库内消费方（`cce-client`、`cce-cli`、独立 workspace
`cce-desktop`、前端 TypeScript 投影）同步修改；文档用简体中文，代码与注释用英文；
注释不引用任何外部计划编号；不新增 `unsafe` 与 `dyn` 分发。

## 设计原则

1. **一个概念一个正典入口**。同一数据的不同视图按域划界并写明归属，禁止再新增与现有
   入口语义重叠的端点；重叠入口要么删除，要么降为明确声明的别名且行为完全一致。
2. **词表必须类型化**。封闭取值集合一律用枚举进入线协议与 OpenAPI schema，禁止用自由
   字符串承接方向、通道、层级、类别等概念；非法值在解码层即被拒绝，不留静默回退。
3. **稳定 id 是唯一的跨端点 join key**。数值 entity id 只允许出现在存储管理语义的
   删除接口中，不得进入查询响应；凡响应给出实体，必须给出可直接传入关系/图接口的
   稳定符号 id。
4. **扁平 DTO + 状态码即成功信号**。成功响应就是业务字段本身，不再重复声明恒真的
   `success` 布尔；失败统一走 `ErrorResponse`。批量与聚合的逐条成败例外，继续带内表达。
5. **内部诊断不上 wire**。流水线阶段耗时、内存水位、调度计数器属于可观测性数据，只进
   日志与 metrics，不进入面向调用方的响应契约；聚合检索的逐子查询语义状态属调用方
   决策信息，保留。
6. **有界探测如实标注**。后端无法廉价给出过滤前总数的端点，`total` 显式为 unknown
   并省略，而不是用返回数或下界值冒充总数；截断必须有 `truncated` 信号。
7. **MCP 是 HTTP 的 intentional 子集**。agent 高频只读意图与写索引能力进入 MCP；
   MCP 独有能力必须先在 HTTP 落地再包装，否则禁止新增 MCP 独有工具。

## 设计决策总表

| 编号 | 议题 | 决策 |
| --- | --- | --- |
| D1 | 搜索双旋钮 | 删除 `query_intent` wire 参数；`query_type` 字段名保留、类型枚举化，只表示召回通道 |
| D2 | 项目寻址 | 删除 Body 中的 `project_path`；非路径作用域查询的 `project_id` 一律必填正数，路径解析是 CLI 层职责 |
| D3 | 搜索命名空间 | 四个搜索入口收敛到 `/api/search` 家族；新增文件路径搜索 HTTP 端点 |
| D4 | 关系三入口 | entity 域（call 有类型视图）与 graph 域（跨域通用遍历）按域划界保留，统一基元消灭行为分叉；tools 定位端点保留但响应补稳定 id |
| D5 | 方向词表 | 全站统一 `in` / `out` / `both`，删除 `forward` / `backward` wire 值 |
| D6 | 列表参数与分页 | 逗号字符串改重复 query 参数 `Vec`；共享 `PageQuery`/`PageMeta` 基元与一组具名默认常量，HTTP 与 MCP 同源引用 |
| D7 | include_external 默认值 | 全站统一默认 `false`（graph 系由默认 true 改为 false） |
| D8 | 标识体系 | 查询响应删除数值 entity id；搜索命中改用结构化 entity refs；`ProjectConfig.id: String` 改 `project_id: i64` |
| D9 | 响应净化 | 删除全部成功 DTO 顶层 `success`；`relation_epoch` 与 `relation_info` 收为一个可平铺的 `RelationMeta`；删除搜索与索引响应的 stages 字段 |
| D10 | 自由 JSON | compress 的 entities 落成类型化 DTO、删除 groups；config 与日志 fields 作为显式豁免的 opaque 字段保留并注明 |
| D11 | 全局 index 遗留端点 | 全部收编到项目作用域路径；删除全局 `POST /api/index`，项目索引触发响应统一为 `IndexResponse` |
| D12 | 无状态工具归位 | parse 与 summary 移入 `/api/tools` 家族；tools 家族内部以是否有 project_id 区分有状态与无状态 |
| D13 | MCP 对齐 | `read_file`、`file_outline`、`file_search` 补 HTTP 端点后 MCP 改为薄包装；MCP Args 一律转换为 `cce-api` DTO，响应直接序列化 DTO，删除手拼 `json!` 载荷 |
| D14 | 运维归位与信封 | retry-queue 移出 health 模块；logs 与 metrics/json 改走统一 `ApiResult` 信封；Prometheus 文本与 WebSocket 日志流为仅有的两个明示例外 |

被否决的备选方案及理由：整体改 `/api/v1` 前缀无收益且 churn 巨大，不采用；删除
entity 命名空间全部端点只保留 graph 通用接口，会牺牲 call 域有类型视图并迫使桌面端
全量重写，不采用（以 D4 划界代替）；把 MCP 工具从 20 个合并到个位数与"agent 高频意图
一个工具"的可用性相悖，不采用；为搜索补 exact 总数与深分页 offset 需召回层支持预截断
计数，超出表面收敛范围，按原则 6 以 unknown 总数如实表达，不在本轮实现。

## 目标端点面

### 搜索家族（D1、D2、D3）

| 端点 | 处置 | 说明 |
| --- | --- | --- |
| `POST /api/search` | 保留，参数改 | `query_type` 枚举化为 SearchChannel（vector/bm25/hybrid）；删 `query_intent`；删 `project_path`，`project_id` 必填；过滤器组抽为共享结构 |
| `POST /api/search/aggregated` | 保留，参数改 | 同上；逐子查询通道同为该枚举；子查询语义统计保留 |
| `POST /api/tools/keyword-search` | 改路径为 `POST /api/search/keyword` | 参数改名对齐：`top_n` 改 `limit` 并补默认值（见参数基元）；`term_operator` 枚举不变 |
| `POST /api/entities/search` | 改路径为 `POST /api/search/entities` | `kind_filter` 改 `kinds: Vec<String>` 重复参数语义（POST Body 数组）；删 `project_path` |
| `file_search`（现仅 MCP） | 新增 `POST /api/search/files` | 复用 `SearchService::run_file_search`，响应定义为 `cce-api` DTO 后 HTTP 与 MCP 共用 |
| MCP `search`/`aggregated_search`/`keyword_search`/`file_search` | 保留工具名，改实现 | Args 转 `cce-api` 请求 DTO 并调用 `execute_*_request` 同源入口；删除 MCP 侧手写校验与默认值字面量 |

`project_path` 的历史用途是调用方只知道项目根路径时免查 id。删除后该职责上移：CLI 在
本地用项目列表解析路径到 id（解析失败在本地报错，不发请求）；MCP 本就要求 `project_id`，
无影响。服务层 `resolve_project_id` 的路径分支删除，项目不存在与参数非法继续按先行计划
的精确分类映射 404/400。

### 关系与图家族（D4、D5、D7）

按域划界保留两套入口，并把行为分叉点全部抹平：

- entity 域保留有类型 call 视图：函数详情、直接 calls/callers、call-chain、call-path、
  类继承与实现、classification 统计与明细。语义限定 call 域：省略 `domains` 时默认
  call 域（现状），显式传值可覆盖到其他域。
- graph 域保留跨域通用面：ego、path、subgraph、components、communities、export、
  impact、entity-impact、cycles、structural、module、trace、contract 全家桶。
  省略 `domains` 表示全部域。
- 两域共用同一套过滤基元：`exclude_tests`、`directory_prefix`、`excluded_files`、
  `domains`、`include_external`，字段名、类型与默认值全站一致；entity 域的多套参数
  结构体（直连、链、方向）收敛为一个参数结构体加分页基元，handler 统一转换到
  `RelationFilterSpec`，不再逐结构体手写字段搬运。
- 文档中写明等价关系备查：直连 calls 等价于 ego 深度 1 的 out 向调用域结果，call-chain
  等价于 ego 的单向展开，call-path 等价于 graph path 的 call 域限定。等价仅指语义，
  响应形状保持各自有类型视图。
- structural 家族维持前端/结构关系定位，不承接类层次；类继承与实现归 entity 域，不新增
  structural kind 承接。
- tools 定位端点（symbols、references、definition）保留 LSP 式 `path+line(+column)` 输入
  模型，因为编辑器侧调用方天然持有该坐标；但响应必须补稳定 id（见标识体系），使其结果
  可直接传入 entity/graph 接口，消除"定位得到、图查不了"的断链。

### 文件读取家族（D13）

新增两个项目作用域 GET 端点，路径参数用 query 承接项目相对路径（与 graph module
端点现行做法一致，避免路径含斜杠的模板匹配歧义）：

- 文件内容窗口：对应 MCP `read_file` 的有界、行号化读取，复用共享
  `tools::read_file` 的根目录沙箱与截断语义。
- 文件大纲：对应 MCP `file_outline`，复用共享大纲服务。

响应 DTO 定义在 `cce-api`，HTTP handler 与 MCP 工具输出共用同一类型，删除 MCP
`files.rs` 当前的手拼字段。

### 索引与无状态工具家族（D11、D12）

全局 index 端点存在两个问题：触发索引有全局与项目两套入口；统计与删除的项目作用域
靠 query 里的 `project_id`，与项目模型确立后的路径作用域惯例不一致。处置如下：

| 现端点 | 处置 |
| --- | --- |
| `POST /api/index` | 删除。调用方先建项目（或用已注册项目），再 `POST /api/project/{id}/index`；CLI 的全局 index run 改为该两步语义 |
| `DELETE /api/index` | 改为 `DELETE /api/project/{id}/index`；`ClearIndexRequest` 删除 `project_id` 字段 |
| `DELETE /api/index/file/{path}`、`DELETE /api/index/entity/{id}`、`DELETE /api/index/batch` | 改为 `DELETE /api/project/{id}/index/file/{path}` 等同前缀；`StorageQuery` 不再需要，`BatchDeleteRequest` 保持不带项目字段 |
| `GET /api/index/stats` | 改为 `GET /api/project/{id}/index/stats` |
| `POST /api/index/incremental` | 改为 `POST /api/project/{id}/index/incremental`；`IncrementalIndexRequest` 删除 `project_id` 字段 |
| `POST /api/parse` | 改路径为 `POST /api/tools/parse` |
| `POST /api/summary` | 改路径为 `POST /api/tools/summary` |

项目索引触发的响应形状去重：现 `ProjectIndexResponse` 是 `IndexResponse` 的子集且
计数命名不同（`indexed_files` 对 `files_indexed`）。统一为 `IndexResponse` 并补
`project_id` 字段，删除 `ProjectIndexResponse`。`GET /api/storage/status` 保持全局端点，
因为它报告的是实例级后端组件状态而非项目数据；其 handler 当前已是全局诊断，无需改动。

parse 响应中的数值 id 是解析本地序号而非全局标识：`EntityInfo.id` 改名 `ordinal`，
`RelationInfo.caller_id/callee_id` 改名 `caller_ordinal/callee_ordinal`，避免调用方误作
join key。

### 运维家族（D14）

- retry-queue 五个端点（状态、处理、清理、dead 列表、dead 清理）的 handler 从
  `health.rs` 移到独立模块，OpenAPI tag 改为 `Retry Queue`；路径不变，因为路径本身
  已清晰，错位只在代码组织与 tag。
- admission stats 的 handler 从 ingest 模块移到独立文件，tag 为 `Admission`；路径不变。
- logs 家族（列表、文件列表、下载、删除、轮换、配置读写）改走 `ApiResult` 信封：
  成功载荷与现状相同（untagged 平铺，裸数组仍为裸数组，线协议成功形状不变），失败
  一律以 `ErrorResponse` 加状态码返回，删除 handler 内部裸 `StatusCode` 返回。
  下载端点的文件字节流保持原样响应，仅错误路径走信封。
- metrics/json 改走 `ApiResult` 返回类型化快照值；metrics 文本端点保持 Prometheus
  格式原文（协议本身如此，属明示例外）；metrics/history 的裸数组形状不变，仅确认
  错误路径已在信封内。
- `paths.rs` 与 router 中关于 logs 是否在契约内的注释矛盾随本轮消除：logs 在契约内，
  注释统一表述。

## 参数基元设计（D1、D5、D6、D7）

参数收敛的核心是把散落在各 DTO 与 MCP Args 中的重复定义抽成 `cce-api` 的共享基元，
所有端点引用同一定义，默认值与范围校验只写一处。

### 枚举词表

| 概念 | 类型 | 取值 | 替代对象 |
| --- | --- | --- | --- |
| 召回通道 | `SearchChannel` | vector、bm25、hybrid | `query_type: String`（search 与 sub-query 共用） |
| 遍历方向 | `GraphDirection` | in、out、both | ego 现行同义三值保留为正典；删除 call-chain 与 MCP 的 forward/backward |
| 结构方向 | 复用 `GraphDirection` | in、out（both 非法，校验拒绝） | structural 自写 match |
| 图层级 | `GraphLevel` | entity、file | cycles 的 `level` 与 entity-impact 的 `scope` 两个 String 统一为同一枚举 |
| 结构关系家族 | `StructuralKind` | 现行八个家族名 | structural 的 `kind: String` |
| 维基章节 | `WikiSection` | files、entities、dep_graph、external_deps、metrics、clusters、reading_path、mermaid | `sections` 逗号字符串 |
| 内容类型与文件类别 | 保持现状校验 | test/generated/dependency；code/config/documentation/schema/other | 注释与校验已在先行计划收敛，HTTP 侧补枚举化以与 MCP schema 对齐 |

方向统一的连带影响：entity 域 call-chain 的对外 wire 值由 forward/backward 改为
out/（in 查 callers），服务层 `CallDirection` 内部枚举同步改名或在转换层映射并删除
旧词；MCP `call_chain` 工具的 direction 参数与锁定该词表的测试同步更新。响应中回显的
方向字段输出规范值（in/out/both），不再回显用户输入原文。

### 分页与列表基元

- `PageQuery`：`offset: usize` 默认 0，`limit: usize` 各家族带具名默认（见下表），
  GET Query 与 POST Body 共用同一结构体定义；logs 的一基页码 `page/page_size` 是日志
  控制台的既有展示语义，保留但在文档中标明为唯一例外。
- 列表类参数（`domains`、`relation_types`、`excluded_files`、`kinds`、`sections`、
  wiki 的 `files`）一律用重复参数承载 `Vec<String>`（GET 侧为 repeated query param，
  POST Body 侧为 JSON 数组，现有数组字段如 `exclude_patterns` 不变）。缺省与空数组语义
  全站统一为"不过滤"，唯一例外是 entity call 视图的 `domains` 缺省取 call 域，由 service
  入口的既有默认逻辑承接并在参数文档中明示。
- wiki 的 `files` 保持精确文件路径列表语义，改 repeated 参数；wiki 的双分页
  （file 与 entity 各一套 limit/offset）因导出包结构特殊保留，但字段名与默认值纳入
  基元常量表统一管理。

### 默认值与范围常量表

在 `cce-api` 定义按家族命名的默认与上限常量，HTTP DTO 的 serde 默认函数、service
校验与 MCP Args 的 schemars 范围全部引用同一常量，消除三处字面量漂移：

| 家族 | 默认 limit | 合法范围 | 现状问题 |
| --- | --- | --- | --- |
| 搜索（hybrid/聚合/keyword/文件） | 10 | 1..=100 | keyword 的 top_n 改名 limit 吃默认 10（与 MCP 现行缺省一致） |
| 实体搜索 | 20 | 1..=100 | 维持 |
| 关系直连与调用链 | 20 | 1..=200 | 维持，由 service 入口统一校验 |
| 图分页浏览（ego/subgraph/components/communities） | 2000 | 1..=2000 | ego/subgraph/export 的 limit=0 由静默取 1 改为拒绝（先行计划已部分落地，本轮确认全图面一致） |
| 图导出 | 2000 | 1..=2000 | 维持 |
| contract 列表 | 500 | 1..=500 | 维持 |
| cycles 探测 | 100 | 1..=1000 | 维持上限语义并在文档注明有界探测 |
| structural | 200 | 1..=200 | 维持 |
| classification 明细 | 100 | 1..=1000 | 维持 |

深度参数不强行统一数值（ego 2、path 10、impact 10、call-chain 3、contract 3、trace 3
各有语义），但同样收敛为具名常量并保留"项目配置 clamp 后回显生效值"的既有行为。

范围错误一律拒绝而非 clamp 或静默取整（深度被项目配置 clamp 是例外，因为响应回显
生效深度，调用方可感知）；`include_external` 默认值按 D7 全站 false。

### 校验同源

- POST/PUT Body DTO 全量补 `deny_unknown_fields`（覆盖 index/project/ingest/config/
  watch/wiki 等先行计划未覆盖的请求体）。
- 范围与必填校验只写在 service 入口（search 的 `execute_*_request`、relation 的
  filter 转换、graph 的参数解析各一处），handler 不再手写范围判断，MCP 不再手写
  第二份校验；MCP 的 schemars 仅作 schema 提示，运行时以共享 DTO 校验为准。
- `project_id` 正数校验在各 service 入口统一执行，handler 不逐个重复。

## 标识体系设计（D8）

- **删除数值 entity id 的查询面出现**：`EntitySearchResult.id` 删除，`stable_symbol_id`
  改名 `stable_id` 保持 optional（无关系快照时无稳定 id，如实为空）；`ClassificationRelation`
  的 `caller_id/callee_id` 删除，保留并改名 `caller_stable_id` 与 optional 的
  `callee_stable_id`；tools 的 `CallerEntityInfo.entity_id` 与 `DefinitionLocation.entity_id`
  删除，改 `stable_id`；references 响应给每条引用补 optional 的 `callee_stable_id`，
  使"引用→定义→图查询"一线贯通。
- **搜索命中改结构化引用**：`SearchResultItem` 现有四组平行数组（名称、数值 id、稳定 id、
  逐实体分数）改为单个 `entities` 数组，元素含稳定 id、名称与可选分数，消除平行数组
  错位风险；无关系快照时稳定 id 可为空字符串的情形改为元素可缺省稳定 id 字段（optional），
  不再用空数组表达"有命中无名称"。
- **项目标识统一**：`ProjectConfig.id: String` 改名 `project_id: i64`，与全仓
  `project_id` 数值口径一致；项目列表、详情、创建、更新、删除响应同步。
- **contract 节点双 id 保留**：节点本地 id 用于快照内遍历，`stable_id` 用于跨代际识别，
  这是 contract 域的既有语义，不属于双轨问题；本轮仅在参数文档中明确 contract 查询的
  `node` 参数接受本地 id。
- **seed 输入保留**：关系与图接口的路径/查询标识继续接受稳定 id 或名称类 seed，歧义时
  返回先行计划的 `AMBIGUOUS_SYMBOL` 候选列表；seed 语法在 OpenAPI 参数描述中写明，
  响应一律回显规范稳定 id 而非输入原文（先行计划已落地，本轮仅补文档）。
- **行号基准统一**：所有 wire 行号字段为 1-based 并在字段文档逐一注明；`span_start_row`/
  `span_end_row` 改名 `start_line`/`end_line` 并转 1-based 输出；`call_line` 注明 1-based。
  内部领域字段的 0-based row 命名（`start_row`）只存在于代码内部，不上线。

删除数值 id 的影响面：`cce-client` 返回类型、CLI 搜索与实体命令的打印、桌面端实体搜索
表格与关系视图、前端 TypeScript 消费点，需逐处改为以稳定 id 驱动后续查询。

## 响应基元设计（D9、D10）

### 删除顶层 success

删除对象：按 `pub success` 逐文件清点，范围包括 index、project、search、entity、
graph、contract、wiki、tools、watch、config、storage、metrics cleanup、ingest、
qdrant action 等全部成功 DTO 的顶层布尔，及 `IndexResponse` 等的构造点。保留项：
`ErrorResponse.success = false`（错误信封判别位）、批量与逐条结果内部的条目级状态
（如单文件 symbols 结果的条目 success、batch compress 的成功失败分列）、健康端点的
`healthy`（领域状态而非信封信号）与各计数器字段。

删除后成功判定唯一看 HTTP 状态码（HTTP）或工具结果的 `isError`（MCP），`cce-client`
的 transport 已按状态分类错误，无需改动判定逻辑；CLI 与桌面端对 `success` 字段的
读取点逐处删除。

### RelationMeta 平铺

新增 `RelationMeta` 结构（`relation_epoch: i64` 加 optional `relation_info`），以 serde
平铺方式嵌入 entity、graph、contract、tools 中带关系信息响应的 DTO，取代目前"epoch
一个字段 + relation_info 再一个字段"的逐 DTO 重复声明。fresh 时 `relation_info` 省略、
以 `relation_epoch` 给出版本；stale 时两者同时出现。wiki 响应的双 epoch（data 与
relation）不在此列，保持其清单字段原样，仅成功布尔按上节删除。

搜索响应的新鲜度字段单独处理：现 `relation_epoch: Option` 加 `relation_stale: bool`
改为一个 optional 的 epoch 信息结构平铺，含 epoch 与 stale 两字段；无快照时整组省略，
不再以 epoch=0 哨兵表达缺失。

### 分页元信息统一

- 列表型响应统一补齐 `total: Option<usize>`（unknown 时为 null）、`returned: usize`、
  `truncated: bool` 三字段（平铺在顶层，与各 DTO 现有条目数组字段并存）。适用范围：
  search、entity-search、keyword、文件搜索、calls/callers、call-chain、classification
  明细、contract 节点与 unresolved、metrics history、logs（logs 现有 total/page/page_size
  维持，仅确认语义并注明例外）。
- 图浏览型响应维持领域总量字段（total_nodes、total_edges、total_components、
  total_communities），并补齐缺失的 `truncated`，不再叠加通用三字段，避免同一响应
  两套计数。
- cycles 的 `returned_cycles` 改名 `returned`，并新增 `total: null` 表达有界探测
  不提供全量环总数，与 `truncated` 一起三字段齐全。
- 条目数组的字段名保持各域现名（items、results、relations、nodes、call_chain 等），
  本轮不强制统一数组名，避免无谓 churn；统一的是元信息三字段与语义。

### 内部诊断下线

- `SearchResponse.stages` 与 `IndexResponse.stages` 从 wire 删除。内部的阶段计时类型
  保留在 orchestrator/service 层供日志与 metrics 使用，仅解除与 `cce-api` DTO 的绑定；
  `elapsed_ms` 保留（便宜且为调用方提供粗粒度观测）。
- 聚合搜索的逐子查询统计（状态、候选数、贡献数、耗时、错误）保留，其字段属语义级
  部分降级信息；但聚合的调度计数（planned/executed/succeeded/cache_hits/from_cache）
  仅在聚合端点出现，单查询响应恒零字段已由先行计划的跳过序列化处理，本轮维持。
- `IndexStageTimingsDto`、`QueryStageTimingsDto` 两个 wire 类型随字段删除一并移除。

### 自由 JSON 收敛

- compress：删除 `include_groups` 参数与 `groups` 字段（分组是 grouper 内部中间态，
  非文件级语义承诺）；`entities` 改为类型化 `Vec<CompressEntityInfo>`（名称、kind、
  签名、1-based 起止行），形状与 parse/tools 的符号信息对齐子集。
- 明示豁免：配置信息响应的配置节（`config`/`database`/`embedder`）与日志条目的
  `fields` 保持 opaque JSON。理由：前者是脱敏后的配置投影，本就按结构演进；后者是
  每条日志的结构化字段，形状天然逐条不同。豁免须在 DTO 字段文档中注明"opaque by
  design"，防止后续评审误判为泄漏。错误详情 `details: Option<Value>` 属错误信封
  既有设计，同样保留。

## MCP 对齐设计（D13）

目标：MCP 与 HTTP 观看到同一组 DTO、同一套默认值与校验，差异只保留在传输层
（`structuredContent` 对 JSON body、无成功信封对 `success` 平铺，均已由先行计划确立）。

- Args 去重：`SearchArgs` 等结构体保留为 MCP 入参形状（承担 schemars 提示），但字段
  名、默认值、范围与对应的 `cce-api` 请求 DTO 一一对齐，转换函数集中放在各 handler
  模块；relation 与 graph 工具补齐现缺的过滤字段（domains、include_external、
  exclude_tests 等），使 MCP 能表达 HTTP 能表达的查询。默认值引用 `cce-api` 常量，
  删除 MCP 侧字面量。
- 响应去手拼：`entity_callees`/`entity_callers`/`call_chain`/`entity_detail` 直接输出
  HTTP 同款 DTO；`read_file`/`file_outline`/`file_search` 改用在 `cce-api` 新定义的
  DTO（与新增 HTTP 端点共用）；`graph_module`/`graph_ego`/`graph_trace` 已用 wire
  DTO 的维持。`json!` 手拼仅允许出现在参数转换的中间步骤，不直接作为响应。
- 工具清单不变：维持 20 个工具与 profile 分级；`profile.rs` 的注释更新为本设计的目标
  形态表述（intentional 子集），并新增一条维护规则注释：新增 HTTP 查询端点默认不进
  MCP，仅当属 agent 高频只读意图时才在同一变更中补充工具与 profile 行。

## 实施顺序

每阶段独立可编译、可验证，阶段内同步改全部消费方（server、shared、client、MCP、
CLI、desktop、前端投影），不留中间双轨状态。

### 阶段一：参数与标识基元（cce-api 与 service 入口）

- 在 `cce-api` 新增枚举类型（SearchChannel、GraphDirection、GraphLevel、StructuralKind、
  WikiSection，均 serde snake_case 加 utoipa 派生）、`PageQuery`/`PageMeta` 结构与
  `RelationMeta` 结构、按家族命名的默认值/范围常量，分页与新鲜度基元先以平铺字段方式
  供后续阶段挂载。
- 关系参数结构体收敛：entity 域三套参数合成一套加分页基元；方向统一 in/out/both，
  删除 forward/backward 的 wire 接受（服务层内部枚举同步改名，MCP direction 词表同步）；
  `include_external` 默认值全站改 false；列表参数改 `Vec`（repeated query 参数）。
- 搜索参数先行收敛：删除 `query_intent` 全链路（DTO、service spec、MCP Args、CLI flag、
  desktop 调用点），`query_type` 类型枚举化为 `SearchChannel`（字段名不变，避免无谓
  改名扩散），删除 `project_path`
  全链路（DTO、service 解析、MCP 转换、CLI 改为本地路径→id 解析）。
- 数值 id 消退（与阶段三的 success 删除分开执行以便定位问题）：entity-search、
  classification、tools 响应删除数值 id 并补稳定 id 字段；`ProjectConfig` 改
  `project_id: i64`；parse 的本地序号改名 ordinal；行号字段改名并统一 1-based 输出。
- 全部 POST/PUT 请求 DTO 补 `deny_unknown_fields`。

### 阶段二：搜索家族归一与文件端点落地

- 路径迁移：keyword-search 与 entities/search 移入 `/api/search/*`；`paths.rs`、
  router、client、CLI、desktop、前端调用同步改路径。
- 新增 `POST /api/search/files` 与项目文件内容/大纲两个 GET 端点，DTO 定义在
  `cce-api`；MCP 三个对应工具改走新 DTO 并删除手拼输出。
- keyword 的 `top_n` 改名 `limit` 吃基元默认值；MCP keyword 工具的入参同步改名
  （MCP 参数名变更属本轮允许的破坏面）。

### 阶段三：响应净化

- 删除全部成功 DTO 顶层 `success` 并清理构造点与消费方读取点（含 ingest、qdrant
  action、watch、config 等非查询面响应，避免信封纪律再分叉）。
- `RelationMeta` 平铺替换各 DTO 的 epoch/relation_info 双字段；搜索新鲜度组改为
  optional 结构；
- 列表型响应补齐 `total`/`returned`/`truncated` 三字段，cycles 字段改名对齐；
  图浏览型响应补齐缺失 truncated。
- 删除搜索与索引响应的 stages 字段及两个 wire 计时类型，内部计时类型与 DTO 解绑。
- compress 删除 groups 分支，entities 类型化；`BatchCompressRequest` 的
  `include_entities`/删除后的参数同步。
- 搜索命中结构化：`SearchResultItem` 四组平行字段合并为 `entities` 数组，orchestrator
  结果到 wire DTO 的转换与 MCP 输出同步。

### 阶段四：索引与工具路径收编

- 全局 index 端点按目标表逐条改路径至项目作用域，删除 `POST /api/index` 与
  `IndexRequest`；CLI index run 改为"解析/创建项目 → 项目索引触发"语义；
  `POST /api/project/{id}/index` 响应统一为 `IndexResponse`，删除
  `ProjectIndexResponse`；parse 与 summary 改走 `/api/tools/*`。
- `paths.rs` 模板与 `project_scoped` 展开规则不变，仅替换模板字符串与删除项；
  client 的 index/storage 模块、desktop 的 index_service 同步。

### 阶段五：运维归位与信封补全

- retry-queue handler 迁至独立模块并改 tag；admission stats handler 归位；logs 家族
  与 metrics/json 改走 `ApiResult`。
- 消除 logs 契约注释矛盾；更新 `docs/app/api` 下两份 API 文档的端点与参数说明。

### 阶段六：MCP 全面对齐与收尾

- MCP relation/graph 工具补齐过滤字段并改用 DTO 直出；Args 默认值改引 `cce-api`
  常量；`profile.rs` 注释按目标形态更新。
- OpenAPI 双快照（默认与 admission）刷新，重新生成前端 TypeScript schema 投影与
  API 清单文档；逐项核对 CLI 与 desktop 对全部改名/删除字段的引用。
- 全仓审计：wire 词表无 forward/backward（代码注释中的历史描述除外）、无 `project_path`、
  无 `query_intent`、查询 DTO 无数值 entity id 字段、成功 DTO 无顶层 success、
  无 stages 字段上 wire。

## 明确不做

- 搜索的精确截断前总数与 offset 深分页：需召回层改造，本轮以 `total: null` 如实表达。
- `/api` 版本前缀：当前无版本压力，不为改名而 churn 全仓消费方。
- contract 节点本地 id 与 stable_id 的合并：双 id 是跨代际与快照内遍历的既有语义。
- seed 输入语法的取消：名称类 seed 对 agent 与 CLI 的可用性有实际价值，歧义由
  候选列表机制承接。
- config 与日志 fields 的 opaque JSON 类型化：理由见响应基元一节豁免说明。
- entity 域端点的删除：按 D4 划界保留，本轮以统一基元消除其与 graph 域的行为分叉，
  不以删端点换取表面整齐。

## 验证

- 每阶段结束后运行受影响 crate 的 check、test 与 clippy（经开发机执行，日志落盘
  取回），并运行 `cce-server` 的路由与 OpenAPI 一致性测试及 `cce-client` 契约测试。
- 阶段二与阶段四的路径变更须跑 server 集成测试全集（http_contract、entity/graph、
  storage/search 等既有套件），失败即阶段内修复，不带入下一阶段。
- 桌面端独立 workspace 单独 check；前端 TypeScript 投影重新生成后核对 diff 仅包含
  预期 schema 变化。
- 审计命令（rg）覆盖：`forward`/`backward` wire 值、`project_path`、`query_intent`、
  查询 DTO 的数值 id 字段、成功 DTO 顶层 `pub success`（错误信封与条目级状态除外）、
  `stages` wire 字段、逗号分隔的列表字符串参数。审计结果记录在本文件末尾的实施记录中。

## 实施记录

### 基线与核对范围

本记录基于提交 `669b7fd2`（`update query api 1`，165 个文件、+3860/-3315）的源码现状编写；该提交新增本设计文档并落地了绝大部分代码改动，但未附实施记录。核对覆盖 `cce-api`、`cce-server`、`cce-server-shared`、`cce-mcp`、`cce-client`、`cce-cli`、`cce-desktop`、OpenAPI 双快照与前端 TypeScript 投影。

### 阶段进度

| 阶段 | 范围 | 状态 | 核对要点 |
| --- | --- | --- | --- |
| 一 | 参数与标识基元 | 已完成 | `SearchChannel`、`GraphDirection`、`GraphLevel`、`StructuralKind`、`WikiSection`、`PageQuery`、`PageMeta`、`RelationMeta` 与按家族命名的默认/上限常量已在 `cce-api` 落地；查询响应无数值 entity id，parse 用 `ordinal`，`ProjectConfig.project_id` 为 `i64`；请求 DTO 补 `deny_unknown_fields` |
| 二 | 搜索家族归一与文件端点 | 已完成 | `/api/search/keyword`、`/api/search/entities`、`/api/search/files` 与两个项目文件读取端点均在 router 注册，MCP 对应工具改走共享 DTO |
| 三 | 响应净化 | 已完成 | 成功 DTO 顶层 `success` 删除，`RelationMeta` 与 `PageMeta` 平铺，搜索命中改结构化 `entities`，`stages` 不上 wire，compress 类型化且无 `groups` |
| 四 | 索引与工具路径收编 | 已完成 | 全局 `/api/index` 删除，索引管理收编至 `/api/project/{project_id}/index/*`，`ProjectIndexResponse` 合并为 `IndexResponse`，parse/summary 迁至 `/api/tools/*` |
| 五 | 运维归位与信封补全 | 已完成 | retry-queue 与 admission stats 独立成模块并改 tag，logs 与 metrics/json 走 `ApiResult`，`paths.rs` 注释矛盾消除 |
| 六 | MCP 对齐与契约产物 | 已完成 | MCP 主体已改 DTO 直出与共享过滤基元；本轮补齐双快照、前端投影、API 清单、手工 API 文档与 MCP 收尾 |

### 逐决策核对

| 决策 | 落地情况 |
| --- | --- |
| D1 搜索双旋钮 | `query_type` 为 `SearchChannel`，`query_intent` 线参数已删；服务端决策保留在编排器内部 |
| D2 项目寻址 | 线协议无 `project_path`，`project_id` 必填正数；CLI 保留本地 `--project-path` 解析为 ID |
| D3 搜索命名空间 | 五个搜索端点统一在 `/api/search/*`，新增文件搜索与文件读取端点 |
| D4 关系三入口 | entity 域 call 视图与 graph 域通用遍历按域划界，共用 `RelationFilterSpec` 与过滤基元 |
| D5 方向词表 | 全站 `in`/`out`/`both`，结构关系仅 `in`/`out`；无 `forward`/`backward` wire 值 |
| D6 列表与分页 | 列表参数改 `Vec`，`PageQuery`/`PageMeta` 与具名常量在 HTTP 与 MCP 共享 |
| D7 include_external | 全站默认 `false` |
| D8 标识体系 | 查询响应无数值 entity id，搜索命中用 `SearchEntityRef`，项目标识统一 `project_id: i64` |
| D9 响应净化 | 顶层 `success` 与 `stages` 删除，`RelationMeta` 与 `PageMeta` 平铺 |
| D10 自由 JSON | compress `entities` 为 `CompressEntityInfo` 且无 `groups`；配置与日志 `fields` 明示豁免 |
| D11 全局 index 遗留 | 全部收编至项目作用域，索引触发响应统一 `IndexResponse` |
| D12 无状态工具归位 | parse 与 summary 迁至 `/api/tools/*` |
| D13 MCP 对齐 | 维持 20 个工具，查询与文件工具直出 `cce-api` DTO，过滤字段与方向词表同源 |
| D14 运维归位与信封 | retry-queue tag 为 `Retry Queue`，logs 与 metrics/json 走 `ApiResult`，Prometheus 文本与 WebSocket 为明示例外 |

### 本轮修正的契约缺陷

核对时发现并修复三处会阻断契约生成与验证的问题：

1. `entity_search.rs` 与 `tools/keyword.rs` 的 `#[utoipa::path]` 注解仍写迁移前路径 `/api/entities/search` 与 `/api/tools/keyword-search`，与 router 冲突，`routes_match_openapi_paths` 测试失败；已改为 `/api/search/entities` 与 `/api/search/keyword`，后者 tag 归为 `Search`。
2. `WikiSection` 只作为查询参数数组元素被引用，未注册到 OpenAPI 组件，快照出现悬空 `$ref`，导致前端 `openapi-typescript` 生成失败；已在 `BaseApiDoc` 注册该 schema。
3. 双快照与下游产物滞后于 router：已刷新 `openapi.json`（96 个操作 / 88 个路径）与 `openapi-admission.json`（101 个操作 / 93 个路径），重新生成 `frontend/src/lib/api/schema.d.ts` 与 `docs/app/server` 端点清单；同步更新 `docs/app/api` 手工文档中迁移的路径、分页元信息与响应格式，并修正清单生成脚本中的旧信封约定。

### 审计结果

- `cce-api`、`cce-server`、`cce-mcp` 中线协议 `query_intent`、`project_path`、`"forward"`/`"backward"` 均为 0；`cce-orchestrator` 内部保留 `QueryIntent` 作为服务端决策输入，不上 wire。
- `cce-api` 中顶层 `pub success` 仅 3 处，全部属于错误信封或条目级状态（`ErrorResponse`、`FileSummaryItem`、`FileSymbolResult`）；`stages` wire 字段为 0；`deny_unknown_fields` 覆盖 33 处请求 DTO；`RelationMeta` 平铺 28 处、`PageMeta` 平铺 12 处。
- 查询响应无数值 entity id；`SearchResultItem.entities` 为结构化引用；`EntitySearchResult.stable_id`、tools 定位结果的 `stable_id`/`callee_stable_id` 均已补齐，与关系/图查询的 seed 打通。
- MCP 维持 20 个工具；`read_file`、`file_outline`、`file_search`、`entity_callees`、`entity_callers`、`call_chain`、`entity_detail` 均直出 `cce-api` DTO。

### 收尾实施

按上述遗留清单完成以下收尾：

- MCP 表面：`profile.rs` 明确 20 个工具是 HTTP 能力的有意子集，并写明能力表与可缓存子集的维护规则，去掉与无兼容约束相冲突的措辞；`handler.rs` 的 `call_chain` 描述改为 `out`/`in` 词表；`handler/project.rs` 的 `incremental_index` 与 `health` 改为类型化载荷结构，消除手拼 `json!`，并保留 `relation` 为 `null` 的既有诊断形状。
- 共享常量：`cce-api` 新增 `MAX_SUB_QUERIES` 并由 `cce-server-shared` 引用；`cce-server-shared` 公开 `READ_FILE_DEFAULT_LINES` 与 `READ_FILE_MAX_LINES`；MCP Args 的 `schemars` 约束与运行时默认/上限全部改引 `cce-api` 与共享服务常量，并新增 schema 边界与契约常量一致性测试。
- 手工文档：刷新 `cli-api-comparison.md`、`entity.md`、`project.md`、`metrics-history.md`、`config-reload.md`、`project-config.md`、`watch.md`、`metrics.md`、`tools.md`，统一 `{project_id}`、字符串稳定 ID、规范方向词、平铺分页与关系元信息、无顶层 `success` 信封；全文链接校验通过。
- 集成测试与契约守卫：修复 `http_entity_graph.rs` 中仍使用 `forward` 与逗号分隔 `ids` 的旧线协议用例；修复 `http_storage_search.rs` 中无法构造未知枚举值的失效用例，改为在 wire 反序列化边界断言拒绝；`openapi.rs` 的注解收集在默认构建下排除 admission handler，使非 admission 构建的路由一致性守卫通过。

### 验证

- `cargo fmt --all -- --check`：通过。
- `cargo clippy --all-targets --all-features`：通过（无 error，仅既有告警，改动文件无新增告警）。
- `cargo test -p cce-mcp --lib`：40 个测试全部通过，含新增的 schema 边界测试。
- `cargo test -p cce-server`（默认构建）：单元与 8 个集成测试文件全部通过（23 + 13 + 17 + 3 + 39 + 1）。
- `cargo test -p cce-server --features admission`：单元与集成测试通过，除下述预存问题外无失败。
- `npm run gen`（`tools/openapi-codegen`）：前端 TypeScript 投影重新生成通过。
- `cargo check --manifest-path crates/app/cce-desktop/Cargo.toml`：受第三方依赖 `gpui-pre-macros v0.3.15` 使用不稳定特性 `trim_prefix_suffix` 阻断，与本次改动无关。

### 遗留边界与预存问题

- `cargo test -p cce-server --features admission --test ingest_shadow_evidence` 的 `commit_applies_one_file_delta_incrementally` 在增量提交时把 `.cce/parse-input-cache` 计入变更文件（实际 2、期望 1），属于 ingest 增量证据链路的预存问题，与查询 API 收敛无关。
- `cce-desktop` 独立 workspace 在当前稳定版工具链下受上游 `gpui-pre-macros` 不稳定特性阻断。
- 全量 `clippy` 的既有告警（`cce-parser` 文档告警、`cce-cli`/`cce-server` 的 `result_large_err` 等）未在本次收敛范围内处理。
