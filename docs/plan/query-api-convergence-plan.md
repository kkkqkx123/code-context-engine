# 查询 API 收敛整改计划

## 背景

查询面分为三部分：HTTP API（`cce-api` 定义路径与 DTO、`cce-server` handler、
`cce-server-shared` service）、MCP 工具（`cce-mcp` 直调同一 service 层）、客户端
（`cce-client` 与 CLI、桌面端镜像 HTTP）。服务层分工本身合理，问题集中在门面层
各自演进、无统一参数与响应规范。项目处于开发期，不做向后兼容。

## 问题清单

### 错误语义

1. HTTP 状态映射不完整：`QUERY_ERROR`、`STORAGE_ERROR`、`INDEX_NOT_INITIALIZED`、
   `PARSE_ERROR` 等错误码未映射到状态码，一律落 500。
2. relation 层把"项目加载失败"与"查询执行失败"折叠为同一内部错误，项目不存在
   与真内部故障不可区分（本应 404）。
3. Tools 组端点（compress、diagnose、keyword-search、symbols、references、
   definition）恒返回 200、错误在响应体带内，与其他端点的 HTTP 状态码错误双轨。
4. search handler 的 OpenAPI 声明与实际状态码漂移（声明 404/503，实际只有
   400 与 500 两类）。

### 参数

5. 关系域 `domains` 是封闭词汇但未校验，拼写错误静默得到空结果；
   communities 的 hub_percentile 解析失败被静默忽略。
6. entity-search 的 limit 为 i64 且无范围校验，与全仓 usize 不一致；
   keyword-search 的 top_n 无默认值、无上限、handler 层无校验。
7. search 的 min_score、rerank_max_candidates 无范围校验。
8. 同一图查询在 HTTP 与 MCP 默认值分叉（ego 默认 depth/limit 不同，
   MCP call_chain 的 limit 默认无上限）。
9. MCP keyword 的 term_operator 非 "and" 即 OR，拼写错误被静默接受。

### 响应

10. `total` 字段三种含义：过滤后分页前总量（graph、search）、本次返回数
    （entity-search、keyword-search）、下界探测值（cycles）。
11. `relation_info` 为无类型 JSON 值，fresh 时字段消失，与 search 面的
    类型化 `relation_stale` 布尔两种表达。
12. FunctionDetail 的 parameters 恒空、return_type 恒空（死字段）；
    calls/callers 响应的 depth 恒 0、call_line 恒空，与 call-chain 端点的
    同名 DTO 语义漂移。
13. classification 明细返回裸数组，与同域其他响应形状不一致。

## 修改方案

### 任务一：错误语义统一

- 补齐 HTTP 状态码映射全表：索引未初始化与存储失败为 503、查询执行失败为
  502、解析错误为 400、工具禁用为 403、预算耗尽为 429。
- relation 错误映射拆分：项目加载失败为 ENTITY_NOT_FOUND（404），执行失败为
  QUERY_ERROR。
- 在 service 层收敛错误码判定：为 search 与 tools 的 service 错误各提供统一的
  错误码方法，HTTP handler 与 MCP 共用，不再各面自行映射。
- Tools 组的 compress、diagnose、keyword-search 改走统一错误信封（ApiResult），
  错误经 HTTP 状态码返回；symbols/references/definition 的工具答案错误改为结构化
  （错误码+消息），同样经信封返回。批量端点的逐条成败保持带内（批量语义本身），
  fold 的降级不报错语义保持不变。

### 任务二：total 语义统一

- 原则：`total` 一律表示"过滤后、分页前总数"，响应条数用 `returned`。
- search 响应新增 `returned`（total 已是真值，保持不变）。
- entity-search 与 keyword-search 的后端无法廉价给出真值总数，故将其字段更名
  为 `returned`（DTO、内部工具类型、MCP 载荷键、CLI 与桌面端消费方同步改）。
- 图环检测同为有界探测，字段命名为 `returned_cycles` 而非 `total_cycles`，
  `truncated` 表示探测触及 `limit`，不提供全量环总数。

### 任务三：参数校验与默认值对齐

- 域词汇校验：在 cce-types 集中定义关系域词汇表，relation 与 graph 两条 service
  路径在入口统一校验 `domains`，未知域返回 INVALID_REQUEST。
- entity-search：limit 改为 usize，handler 校验 1..=100，空查询用空白判定。
- keyword-search：handler 校验 query 非空、top_n 在 1..=100、project_id 为正。
- search：校验 min_score 为有限 [0,1]、rerank_max_candidates 至少为 1，
  HTTP 与 MCP 两面同规则。
- communities：hub_percentile 解析失败或越界返回 400；resolution 必须为有限正数。
- MCP 对齐 HTTP 默认值：graph_ego 的 depth/limit、call_chain 的 limit；
  keyword 的 term_operator 改为严格解析；keyword 的 top_n 补范围校验。

### 任务四：relation_info 类型化

- 在 cce-api 新增 RelationInfo 类型，字段与运行时能力信息一一对应（全部有默认值，
  容忍新增字段演进）。
- entity、graph、contract、wiki、tools 各响应的 relation_info 字段改类型；
  handler 层由 Value 反序列化转换，转换失败按内部错误暴露而非静默丢弃。
- wiki service 内部构造响应处同步转换。

### 任务五：响应形状清理

- 删除 FunctionDetail 的 parameters 与 return_type 死字段（DTO 与 CLI 打印同步）。
- classification 明细由裸数组改为带 relations 与 returned 的具名响应，
  client、CLI、桌面端同步改类型。
- calls/callers 响应的 depth/call_line 在专用端点语义内改为如实填写
  （深度为直接边，call_line 取边起始行）。

### 明确不做的事项

- search 不新增 offset：融合与 rerank 的候选池语义下 offset 会产生误导，
  深翻页由聚合搜索与 keyword/graph 路径覆盖，待检索管线给出明确分页契约再议。
- CallChain* 参数结构体的内联过滤字段不改用 flatten：serde_urlencoded 对
  flatten 的支持不可靠，保留显式字段，handler 统一经 RelationFilterParams 转换。
- 响应中既有的 success 字段不做全仓删除：删除涉及全部 DTO 与三端消费方，
  收益仅为冗余降低，风险不成比例；错误路径已统一为信封是本轮重点。

## 验证方式

- 远程编译与测试在 devs 执行：变更文件经 scp 同步至
  `/data/kkkqkx/cce/repo/` 对应路径，同步后 touch 对应 .rs 文件，
  再跑全 workspace check 与受影响 crate 的 lib 测试（-j4），日志落盘取回。
- 桌面端为独立 workspace，root check 不覆盖；本轮涉及桌面端的改动
  （entity-search limit 类型、keyword/entity 的 returned、classification 形状、
  FunctionDetail 字段）逐文件人工核对消费方引用，并在计划中登记。

## 实施记录

- 任务一至五已按序完成：错误码全表映射与 relation/project 错误拆分、
  search 与 tools 错误码在 service 层统一、Tools 组改走统一错误信封；
  total 语义统一（search 新增 returned，entity-search 与 keyword-search
  更名为 returned）；domains 封闭词汇校验、limit/min_score/rerank/
  hub_percentile/resolution/weight/top_n 校验、MCP 默认值与 HTTP 对齐；
  relation_info 类型化为 RelationCapabilityInfo 并贯通 stamp 与各 DTO；
  删除 FunctionDetail 死字段、classification 明细改具名响应、
  calls/callers 的 depth/call_line 如实填写。
- OpenAPI 双份快照已刷新（响应错误信封新增 400/502/503、新增
  RelationCapabilityInfo 与 ClassificationRelationsResponse 等模式）。
- 验证（devs，-j4）：`cargo check --workspace --all-targets` 通过；
  受影响 crate（cce-types、cce-api、cce-client、cce-server、
  cce-server-shared、cce-mcp、cce-tools、cce-orchestrator、cce-cli）
  全部测试通过；cce-desktop 独立 workspace `cargo check` 通过。
