# 查询 API 契约统一与安全正确性整改方案

## 背景与约束

本文基于对提交 `1958772aa50d37914b341a51fbe884909d75cd3c` 的逐文件源码核对编写，覆盖 HTTP REST、MCP 工具、CLI、`cce-client`、桌面端消费方以及 `cce-server-shared` 服务层。仓库内已有的 `query-api-convergence-plan.md` 完成了部分早期收敛（`returned` 命名、部分错误码映射、工具端点部分改走 `ApiResult`、`domains` 词汇校验、`RelationCapabilityInfo` 类型化等），本方案只处理**当前源码中仍然存在或新确认的问题**，避免重复改动。

遵循根目录 `AGENTS.md`：

- 项目处于 `No-backward-compatible` 阶段，允许直接修改字段名、类型、默认值和删除中间包装结构，不保留双写字段或兼容别名；所有仓库内消费方（含独立 workspace `cce-desktop`）同步修改。
- 代码、配置和代码注释使用英文；本文档使用简体中文；方案以简洁自然语言描述，不粘贴完整代码；注释中不出现任何外部计划编号。
- 测试断言使用 `expect` 而非 `unwrap`；不新增 `unsafe` 和 `dyn` 分发；不改动子模块 gitlink 指针。

## 基线编译阻塞说明

主仓库 HEAD 锁定的 `llm-suite` 子模块提交为 `12fba6f`（提交信息 `rm legacy model in tiktoken`），该提交删除了 `P50kBase`、`P50kEdit`、`R50kBase` 三个编码变体；同时该提交的 `TokenEstimationConfig` 仍要求必填初始化字段 `image_low_detail_tokens`（后续提交 `c3672e9` 才将其移除），而主仓库 `cce-llm-client/src/services/embedding/handler.rs` 既引用了被删的三个编码变体，又未初始化 `image_low_detail_tokens`，导致**未做任何改动的干净仓库在本地默认特性下无法编译通过**。

为使补丁应用后即可在原始检出上编译验证，本方案将相关修复一并纳入：直接删除 `cce-config` 中三个老旧 tiktoken 编码配置，不做任何兼容降级或映射，主仓库配置与 `llm-suite` 新状态（仅 `O200kBase` 与 `Cl100kBase`）完全对齐；并在 `cce-llm-client` 初始化字面量中补 `image_low_detail_tokens: None`（使用子模块默认估值）以满足 `12fba6f` 的必填字段约束。该修复不改任何子模块内容。

## 完整问题清单

### 安全、资源与依赖边界

1. **`/api/tools/compress` 任意文件读取风险**：`CompressRequest` 只接收服务器绝对/相对 `file_path`，服务层 `services/tools/compress.rs` 不解析项目根目录、不做 canonicalize containment 校验，直接交给 `CompressionRetrieval` 读取。同仓库 `tools/file_io.rs` 已有完整根目录沙箱实现，压缩工具未复用。
2. **`/api/tools/compress/batch` 同样无沙箱且协议不受控**：`BatchCompressRequest` 无 `project_id`，handler 裸返回 `Json<BatchCompressResponse>` 恒 HTTP 200，OpenAPI 只声明 200，无法表达整批参数非法或存储级失败；`to_compress_result` 使用 `serde_json::to_value(v).ok()` 静默吞掉序列化失败。
3. **`/api/config` 泄露明文密钥**：`handle_config_info` 直接对 `Settings` 全量 `serde_json::to_value`，`storage.rs`/`embedder.rs` 等配置结构中的 `api_key`、`api_keys`、`password`、自定义 `extra_headers` 均无 `skip_serializing` 或脱敏。项目配置读取接口也需同步检查脱敏。
4. **`GraphNode.validate` UTF-8 字节切片 panic 隐患**：超长 `id` 报错使用字节下标截断拼接，多字节字符跨越边界时 panic；注释声称超长会 trim，实际报错。
5. **默认本地路由缺少请求超时与请求体大小上限**：`create_router_with_frontend` 只挂 metrics 中间件，超时只在 admission token 开启时挂载；大型图遍历或导出可长时间占用任务。
6. **OpenAPI 只在 debug 构建提供 HTTP 端点**：`/api-docs/openapi.json` 被 `cfg(debug_assertions)` 包裹，release 部署无法自描述 schema。
7. **上游子模块编译断点**：如上文所述，`cce-llm-client` 与 `llm-suite` `12fba6f` 不兼容，基线不可编译。

### 位置、标识符与外部目标表示

8. **函数详情行号少 1**：`services/relation/hierarchy.rs` 直接把 0-based 的 `span.start_position.row` 赋给 `start_line`/`end_line`，而搜索接口和 `line_range_opt()` 语义是 1-based（`line_range_opt` 还正确处理 `end_column == 0` 跨行边界）。
9. **MCP 调用关系行号与字段不对称**：MCP `entity_callees` 的 `start_line` 直接输出未加 1 的 `edge.start_line`（与 HTTP `call_line` 相差 1）；`entity_callers` 不返回行号和文件路径；`CallEdge.start_line` 领域字段名本身误导（存的是 0-based row）。
10. **回显输入 seed 而非规范稳定 ID**：`handle_function_detail` 把 `FunctionInfo.id` 设为请求路径原字符串；`handle_function_calls`/`handle_function_callers`/`handle_call_chain`/`handle_call_path`/`class_*` 的 `function_id`/`class_id`/`start_function_id` 同样回显输入裸名或别名，与内部节点使用 `sym_...` 不一致。
11. **跨接口断链**：`EntitySearchResult` 只有元数据数字 `id`，没有 `stable_symbol_id` 字段，调用方拿到结果后无法可靠传入需要 `sym_...` 的关系/图接口。
12. **外部节点用魔法字符串伪装**：直接调用列表中外部目标被写成 `function_id = "external:<name>"`、`file_path = "Unknown"`，且 `CallChainNode` 丢弃 `edge.is_external`；`CallPathResponse` 无路径时因 `skip_serializing_if` 省略 `path` 字段；`CallChainResponse` 丢弃服务已计算的 `page.total`；`implementations` 的 `implementing_classes` 深度硬编码为 0（直接实现深度应为 1）。
13. **`FunctionDetailResponse` 缺顶层 `relation_epoch`**：新鲜快照时没有顶层版本号，只能从过期时的 `relation_info` 间接拿。

### 服务层边界、错误传播与默认语义

14. **`entity_search` 控制器层内存过滤导致漏结果**：handler 用 `limit*5`（至少 100）预取后再按单个 `kind_filter` 过滤，非目标 kind 占比高时截断窗口内无足够目标项，后续匹配行被漏掉；`files_by_ids` 失败 `.unwrap_or_default()` 静默把全部 `file_path` 变成 `None`；`run_entity_search` 返回类型路径显式写 sqlite crate（虽系 re-export）不必要；存储层 `entities_search_fts` 本身支持 SQL 过滤 `excluded_files` 却不支持 `kinds`。
15. **calls/callers 默认混入非调用边且 HTTP/MCP 分叉**：`/function/{id}/calls` 底层 `get_callees_by_entity` 取全部已解析关系（含 import/dependency 等）；HTTP `domains=None` 不过滤 domain 且 `include_external` 默认 true，MCP `entity_callees` 用 `call_domain_options()`（`domains=["call"]`、`include_external=false`）。直接边接口的 `CallChainQueryParams` 暴露 `max_depth` 但底层完全不用。
16. **关系分页参数校验缺失**：calls/callers/call-chain 不校验 `limit`（`0` 或超大值直接进 `.take()`）；classification 接口 `limit` 默认 1000 且无范围校验、响应缺 `relation_epoch`；graph 的 `ego`/`subgraph`/`export` 对 `limit=0` 用 `.max(1)` 静默篡改入参而不是报错；MCP relations 的 `limit`/`max_depth` 无运行时校验且 `CallChainArgs.max_depth` 注释错误声称“0 表示不限深度”（实际 0 深度或受项目上限 clamp）。
17. **其他静默吞错与宽容回退**：`tools/keyword.rs` 的 `store.for_project` 失败用 `if let Ok` 静默跳过元数据过滤；`handlers/storage.rs` 的 `handle_index_stats` 把关系计数失败 `.unwrap_or((0,0))` 伪装为 0；`FoldRequest.mode` 和 `KeywordOperator::parse` 对未知值静默回退（前者回退 `detailed`，后者回退 `Or`）；`BatchFoldRequest.max_concurrency` 注释声称“忽略、顺序执行”但代码实际传递并生效。
18. **方向与内容类型词表混乱**：`CallDirection` 接受 6 个词而 HTTP 报错只写 4 个，HTTP 回显用户输入字符串而 MCP 输出 `direction.label()`；图方向 `GraphDirectionSpec::parse` 接受 8 个词而报错只写 3 个，`graph/structural` 又另写一套 6 词 match；`exclude_content_types` 模型注释只写 test，实际还有 `generate` 动词别名等 7 个别名。
19. **项目不存在/参数错误与内部错误状态码交叉错配**：`resolve_project_id` 按路径找不到项目或配置损坏都返回 `ProjectServiceError::Invalid`，handler 一律映射为 `INVALID_INPUT` 400；而 `SearchServiceError::Project` 和 `RelationServiceError::Project`（registry 加载失败）又统一映射 `ENTITY_NOT_FOUND` 404。

### 参数校验同源与搜索语义

20. **HTTP search 两个 handler 重复约 300 行解析**，MCP `search`/`aggregated_search` 再手写第三、第四份，且 MCP 漏掉 `limit`（1..=100）、`sub_queries` 数量（HTTP 强制 1..=10，MCP schema 写 1..=16 且运行时不查长度）、glob 合法性校验。
21. **`SearchResponse` 单查询/聚合字段混杂与假耗时**：单查询也输出 `planned_sub_queries: 1`、空 `failed_sub_queries` 等聚合字段；`response_render_ms` 在构造 `Json` 之前测量恒接近 0；`SearchOutcome.total` 注释称“截断前总数”，实际 `searcher_core` 写的是流程后 `results.len()`，与 `returned` 恒等。
22. **查询参数类型过宽且拼错字段被静默丢弃**：`exclude_content_types` 注释过时、`query_intent` 名字误导（仅在 `enable_intent_based_weights` 开启时改融合权重，不改变召回通道，传 `bm25 + semantic` 仍只跑 BM25）；`CommunitiesQuery.hub_percentile` 用 `String` 再手解析 f64；请求 DTO 普遍未加 `#[serde(deny_unknown_fields)]`。
23. **折叠与关键字参数无语义强类型**：`mode` 用 `Option<String>` 任意字符串静默降级；MCP `keyword_search` 的 `term_operator` 是 `Option<String>` 并靠非 `"and"` 即 OR 解析。

### 响应信封、错误模型与提取器

24. **6 个工具响应存在双层壳**：`CompressApiResponse`、`DiagnoseApiResponse`、`KeywordSearchApiResponse` 以及 `GetSymbolsResponse`、`FindReferencesResponse`、`GotoDefinitionResponse` 内部都有 `result: Option<...>`、`error: Option<String>`。成功时 200 响应多一层 `result` 包装，失败时外层 `ErrorResponse` 的 `error` 是对象而内层 200 schema 的 `error` 是字符串，同一字段两种类型。`fold` 单文件接口裸 `Json<FoldResponse>` 且 `success: true` 恒真硬编码。
25. **框架默认 rejection 绕过统一 JSON 错误**：所有 handler 直接用 axum `Json`/`Query`/`Path` 提取器，请求 JSON 语法错、字段类型错、query 参数类型错返回 `text/plain` 的 400/422，与 OpenAPI 声明的 `ErrorResponse` 不符，`cce-client` 无法解析出 `code`。
26. **`ErrorDetail.details` 多义且双重编码**：类型是 `Option<String>`，多义 seed 把 `Vec<SymbolCandidate>` 序列化成 JSON 字符串塞进去，未知 seed 又塞英文提示句；存在两份同字段 `SymbolCandidate`（`cce-api` 与 `relation/error.rs`）；`cce-client` 只能二次 `serde_json::from_str` 解析 `details`；`CliError` 只有 `{code, message}` 丢失 `details` 与 `field`。
27. **HTTP 状态码映射不合理**：`QUERY_ERROR` 映射 502 导致本地查询执行错误被客户端视为可重试的上游网关故障；`AMBIGUOUS_SYMBOL` 用 400 而非语义更准确的 409 Conflict。
28. **观测/运维响应零散不一致**：`handle_clear_index` 部分后端失败返回 HTTP 200 + `success:false` 无错误码，`cce-client` 只看 HTTP 状态判成功；`metrics/json` 错误时手拼 `{"error":"字符串"}`；`metrics/history` 返回裸数组；`symbol_kind_name` 用 `format!("{kind:?}")` 输出 PascalCase（非稳定 snake_case wire 契约）。

### MCP 输出协议与图 DTO 防腐

29. **MCP 工具只输出文本 JSON**：未设置 `CallToolResult.structured_content`（`structuredContent`），所有消费方必须解析 text block 字符串；手写 `json!` 拼键导致 `search` 输出 `sources` 而 HTTP 是 `sources_used`，`entity_detail` 输出结构与 HTTP `FunctionInfo` 不同。
30. **MCP 图工具注释、默认值与 DTO 转换漂移**：`GraphEgoArgs` 注释写默认 depth=1/limit=500，代码是 2/2000；直接序列化 orchestrator 域节点 `view.nodes`，绕过 HTTP `convert_graph` 的模型转换与校验。

### 客户端、CLI 与桌面端

31. **CLI `search query` 必触发服务端 400**：局部 `project_id: i64` 必填且与全局 `global=true` 的 `-P/--project-id` 重复声明短选项，构造请求时又同时传 `project_id: Some(...)` 与 `project_path`，服务端规定二者互斥必报 `Ambiguous project specification`。
32. **`agg-search` 丢失全局参数与子查询顺序**：子命令短参用 `-p` 与全局 `-P` 不一致，`cli.rs` 分发时不传全局 `project_id` 与 `--format`；按 `bm25`、`vector`、`hybrid` 分组循环组装导致用户交错输入顺序被打乱；`split_weighted_query` 对 `@0`、`@abc`、`@1.5` 静默把整串当查询文本；`AggSearch` 错误用 `anyhow::bail!` 丢失 wire code。
33. **`cce-client` 细节缺陷**：只设整请求 timeout（可达 300s）未设 `connect_timeout`；错误模型不解析 `field`、对 5xx 丢弃服务端具体 `code` 和 `details`。

### 文档与注释漂移

34. `docs/app/api/README.md` 错误写成功响应为 `{success:true, data:{...}}`、路径占位符用 `:id`、遗漏大量端点；`docs/app/api/cli-api-comparison.md` 虚写 `hierarchical/summary` 查询类型和函数详情参数/返回类型独立字段、相对源码链接层级错误；多处代码 doc 注释与实现不符（`exclude_content_types`、`max_concurrency`、`GraphNode` trim、`GraphEgoArgs` 默认值、`max_depth` unlimited 等）。

---

## 修改方案与实施顺序

以下改动按依赖顺序执行，每一步同步更新仓库内消费方与测试。

### 第一步：编译基线、安全边界与上游断点修复

- 直接删除 `cce-config::modules::TiktokenEncoding` 的 `P50kBase`、`P50kEdit`、`R50kBase` 三个老旧编码配置，不保留兼容映射；`cce-llm-client` 映射到 `llm-suite` 时只剩 `O200kBase` 与 `Cl100kBase` 两个穷尽分支，并在初始化字面量中补 `image_low_detail_tokens: None`；不修改 `llm-suite` 检出提交。
- `CompressRequest` 与 `BatchCompressRequest` 增加必填 `project_id: i64`，`file_path`/`file_paths` 明确为**项目相对路径**。`compress`/`compress_batch` 服务接收 `&SharedContext`，通过 `project_registry().get_or_load(project_id)` 获取 `root_path`，复用 `resolve_project_file` 做相对路径与 canonicalize containment 校验（把该校验函数的可见性放宽到服务模块内可用）。单文件非法路径/越界 symlink 返回参数错误；批量中单个文件解析失败记入该批失败项（附结构化 `ErrorDetail`），整批请求非法（`project_id <= 0`、`file_paths` 为空或超过 100、并发不在 1..=16）通过 `ApiResult` 返回非 200 错误。同步 client、CLI、桌面端传参。
- 新增配置脱敏函数：对序列化后的 `serde_json::Value` 递归遍历对象，键名（小写）命中 `api_key`、`api_keys`、`password`、`secret`、`secret_key`、`access_key`、`access_token`、`refresh_token`、`api_key_file` 或 `extra_headers` 时替换为固定脱敏占位（`extra_headers` 保留键名但值全部脱敏）。应用于全局 `/api/config` 与项目配置读取响应，并加“注入测试密钥后响应 JSON 不含明文”的单测。
- 修复 `GraphNode.validate`：错误消息不再切片原 `id`，只报告实际长度，并修正 trim 注释。
- 在 `middleware.rs` 增加本地请求超时中间件（默认 300 秒，超时返回 504 + 统一 `ErrorResponse` JSON），挂到本地 `api_routes()` 的 API 路由层（不包裹静态页面），并加 `DefaultBodyLimit`（10 MiB）限制非流式请求体；超限错误由自定义 JSON 提取器统一输出。

### 第二步：行号、稳定 ID 与关系语义统一

- `function_detail` 使用 `entity.span.line_range_opt()` 计算 1-based 起止行（不可用时回退 `row + 1`），`FunctionDetailResponse` 增加 `relation_epoch: i64`。
- 所有实体/关系响应的 ID 字段一律写规范化后的 `stable_id`：`detail.entity.stable_id`、`subject.stable_id`、`page.function.stable_id`、`hierarchy.class.stable_id`；`call_chain` 的 `direction` 统一回显规范 label（`forward`/`backward`），`CallChainResponse` 增加 `total` 与 `returned`。
- `CallChainNode` 增加 `is_external: bool`；外部目标 `function_id` 与 `file_path` 改为 `Option<String>`（外部节点无本地文件与符号稳定 ID 时为 `None`，`function_name` 保留目标名），去掉 `"external:..."` 和 `"Unknown"` 哨兵。`CallPathResponse.path` 去掉 `skip_serializing_if`，无路径时显式返回空数组。`implementations` 的直接实现类深度如实填 `1`。同步桌面端与 CLI 打印处。
- `CallEdge` 中表示调用行号的 0-based 字段重命名为 `start_row`（若字段来自跨 crate 公共类型，则在使用处统一 `+ 1` 并修正注释），消除 0-based/1-based 命名歧义。
- 统一调用域默认行为：直接 `calls`/`callers` 使用不含 `max_depth` 的新参数结构 `DirectCallsQueryParams`；未显式传 `domains` 时默认限定 `["call"]`；HTTP 与 MCP 的 `include_external` 默认值统一为 `false`（显式传 `true` 才包含外部目标），HTTP 与 MCP 都支持 `domains`/`include_external`/分页参数并复用共享 `RelationFilterSpec` 转换。`call_chain` 同样默认 `domains=["call"]`、`include_external=false`（显式参数可覆盖），MCP `EntityArgs`/`CallChainArgs` 补对应可选过滤字段。
- 关系参数共享校验放入 `cce-server-shared` 的 `relation/filter.rs`：`limit` 必须在 `1..=200`（直接边与调用链默认 20），`max_depth` 必须在 `1..=64` 且服务层仍按项目 `max_call_depth` clamp 并在响应回显生效深度；删除“0 表示 unlimited”的错误注释。
- `CallDirection` 规范词收敛为 `forward`、`backward`（`default_direction` 改为 `forward`，错误文案与 MCP schema 同步只列这两个词）；图方向收敛为 `in`、`out`、`both`，`graph/structural` 复用同一 `GraphDirectionSpec` 解析不再自写一套同义词；`exclude_content_types` 收敛规范值 `test`、`generated`、`dependency` 并更新注释与 MCP schema。
- 方向校验、词表校验失败返回 `INVALID_INPUT` 400；项目解析错误用 `ProjectServiceError` 的精确分类：不存在/路径未注册映射 `ENTITY_NOT_FOUND`（404），参数格式非法映射 `INVALID_INPUT`（400），存储/元数据不可用映射 `SERVICE_UNAVAILABLE`（503），其他冲突映射 `CONFLICT`（409）；registry 加载内部失败不再伪装成 `ENTITY_NOT_FOUND`，改映射 `SERVICE_UNAVAILABLE` 或 `INTERNAL_ERROR`。

### 第三步：元数据实体搜索下推与错误传播

- 在 `MetadataStorage::entities_search_fts` 增加 `kinds: &[String]` 参数并同步全部实现与调用方：SQLite 在 FTS 查询 SQL 拼接 `e.kind IN (...)`（参数编号顺延），PostgreSQL 使用 `e.kind = ANY($n)` 绑定字符串数组；`QueryCoordinator::search_entities` / `search_entities_at_view` 同步透传 `kinds`（其它现有调用方传 `&[]`）。
- `SearchService::run_entity_search` 改签名接收 `limit: usize, kinds: &[String]`，返回 `cce_storage_common::metadb::EntityRecord`；HTTP `entity_search` handler 直接下推 `kind_filter`，删除 `limit*5` 预取窗口与控制器内存过滤。
- 把 `entity_search` 的结果映射（含 `files_by_ids` 补路径）放入服务层或 handler 的可失败路径：`metadata_store` 不可用返回 `SERVICE_UNAVAILABLE`；`files_by_ids` 失败返回明确 `STORAGE_ERROR`/`QUERY_ERROR` 而不是 `.unwrap_or_default()`。`EntitySearchResult` 新增 `stable_symbol_id: Option<String>`（从当前关系快照的 symbol key 查询真实稳定 ID，不填 `entity:<id>` 回退哨兵）。`EntitySearchRequest.kind_filter` 空白字符串按参数错误拒绝。

### 第四步：错误对象、状态码与统一提取器

- `ErrorDetail` 增加 `field: Option<String>`、`hint: Option<String>`（均 `skip_serializing_if`），`details` 改为 `Option<serde_json::Value>`。`ErrorResponse` 提供 `new`、`with_details(code, message, details: impl Into<serde_json::Value>)`、`with_field` / `with_hint` 链式构造器，原有传 `String` 的 `with_details` 调用自动变成原生 JSON 字符串值、无需大面积改动。
- 合并两份 `SymbolCandidate`：`relation/error.rs` 直接复用 `cce_api::models::SymbolCandidate`，`services::relation` 继续 re-export 同一名称保持内部路径统一。`relation_error_parts` 返回 `(code, message, Option<Value>, Option<String> hint)`：多义符号的 `details` 为 `json!(candidates)` 原生数组，`hint` 放操作建议字符串；未知 seed/未知契约节点的提示放 `hint` 字段，`details` 不再混装散文。
- 修正 `status_for_code`：`QUERY_ERROR` 映射 500；`AMBIGUOUS_SYMBOL` 映射 409；同步更新 handler 的 `#[utoipa::path]` 状态码注解与单测。
- 在 `cce-server/src/api/extract.rs` 定义自有 `Json<T>`、`Query<T>`、`Path<T>` 包装类型（放在 `extract` 模块下使类型末段标识符仍为 `Json`/`Query`/`Path`，utoipa 的 axum 扩展按末段名识别 body 与 path/query 参数，**无需改动宏注解即可保持 schema 识别**）。内部委托 axum 原生提取器，失败时把 rejection 转成 `ErrorResponse` JSON：body JSON 语法/类型错误统一 HTTP 400 `INVALID_REQUEST`，请求体超限 HTTP 413，query/path 解析错误 HTTP 400，均带可读 message 而非纯文本。提供 `From`/`IntoInner` 与 `IntoResponse`（`Json<T>` 可直接用于少数裸 JSON 响应）。
- 用脚本把 `cce-server/src/api/handlers` 下所有 handler 参数中的 axum `Json`/`Query`/`Path`（含 `Query as QueryParams` 别名）切换到 `crate::api::extract` 对应类型；少数显式声明返回 axum `Json` 的 handler 保持 `axum::Json` 全路径引用以避免冲突。加单元/集成测试验证畸形 JSON 与错误 query 类型返回 `application/json` 的 `ErrorResponse`。

### 第五步：响应壳清理、批量契约与数值/枚举小修

- 删除 `CompressApiResponse`、`DiagnoseApiResponse`、`KeywordSearchApiResponse` 三个壳，单文件接口分别直接返回 `ApiResult<CompressResult>`、`ApiResult<DiagnoseResult>`、`ApiResult<KeywordSearchResult>`。
- `GetSymbolsResponse`、`FindReferencesResponse`、`GotoDefinitionResponse` 删除 `result: Option<...>`、`error` 和不再使用的中间 `*Result` 包装 struct，把业务字段（如 `results`/`success_count`/`fail_count`、`total_count`/`references` 等）平铺到顶层，保留 `success: bool` 与 `relation_info` 以和全站其他扁平 DTO 一致。`to_*_from_orch` 转换函数改为直接填充对应业务字段或返回纯载荷，handler 再统一封装。同步 client 返回类型、CLI 输出逻辑、桌面端 `tools_service.rs`/`tools_view.rs`/`answer.rs`。
- `compress/batch` 返回 `ApiResult<BatchCompressResponse>`；`BatchCompressFailure` 的 `error: String` 改为 `error: ErrorDetail`（含稳定 code+message），消除纯字符串错误。`to_compress_result` 返回 `Result<CompressResult, ErrorResponse>`，序列化失败返回 `INTERNAL_ERROR` 而非 `.ok()` 吞错。
- `handle_fold` 改返回 `ApiResult<FoldResponse>`，删除 `FoldResponse` 中恒为 true 的 `success` 字段（批量项结构不变）。服务层 `tools::fold` 改为返回 `Result<FileFoldResponse, ToolsServiceError>`，新增严格 `parse_fold_mode`（只接受 `detailed`/`minimal`，大小写归一），`fold` 与 `fold_batch` 在未知 mode 时返回 `InvalidInput`（HTTP 400、MCP tool failure），不再静默回退；修正 `max_concurrency` 注释并校验 `1..=16`。
- `KeywordOperator::parse` 改为返回 `Result<Self, ToolsServiceError>`，只接受 `or`/`and`，MCP `KeywordSearchArgs.term_operator` 改复用强类型 `KeywordTermOperator` 枚举或严格 parse 后把错误返回为 `INVALID_INPUT` tool failure。
- `tools/keyword.rs` 中 `store.for_project` 失败改为向上传播 `ToolsServiceError::Execution`，不再静默不带 metadata 过滤继续查。
- `handle_index_stats` 的关系计数失败不再伪装成 `(0,0)`：关系计数不可得时返回 `SERVICE_UNAVAILABLE` 503（或按索引状态字段标记不可用，以简单真实返回 503 为准，检查现有测试预期后实施并同步更新）。
- `handle_clear_index` 在 `!m_result.success` 时返回非 200 错误（503 `SERVICE_UNAVAILABLE`），把各后端执行结果放进 `ErrorResponse.details`（原生 JSON），成功时返回原 `ClearIndexResponse`（`success` 恒 true 保留全站 DTO 惯例）。
- `symbol_kind_name` 等用 Debug 格式化输出实体 kind 的位置改为基于 `serde` 的规范字符串（snake_case），不再依赖 Rust 变体名 Debug 输出。
- `CommunitiesQuery.hub_percentile` 改为 `Option<f64>` 直接反序列化，handler 校验有限性；graph `ego`/`subgraph`/`export` 对 `limit == 0` 返回 400 而非 `.max(1)` 静默篡改。
- 给核心查询请求 DTO 加 `#[serde(deny_unknown_fields)]`：`SearchRequest`、`AggregatedSearchRequest`、`SubQueryRequest`、`EntitySearchRequest`、`CompressRequest`、`BatchCompressRequest`、`DiagnoseRequest`、`FoldRequest`、`BatchFoldRequest`、`BatchFoldItem`、`KeywordSearchRequest`、`GetSymbolsRequest`、`FindReferencesRequest`、`GotoDefinitionRequest`。更新 `query_type`/`query_intent`/`exclude_content_types` doc 注释准确描述实际行为（`query_intent` 明确只在服务端开启意图权重时影响融合权重）。
- `classification` 两个响应补 `relation_epoch: i64`（与 `success: bool`），`ClassificationQueryParams` 增加 `limit` 1..=1000（默认 100）校验；若服务层查询结构不含 stamp 则扩展服务返回值携带 stamp。

### 第六步：搜索参数同源与响应去噪

- 在 `cce-server-shared` 的 `SearchService` 新增 `execute_single_request(&self, request: SearchRequest) -> Result<SearchResponse, ErrorResponse>` 与 `execute_aggregated_request(&self, request: AggregatedSearchRequest) -> Result<SearchResponse, ErrorResponse>`。把 HTTP handler 现有的全部校验（project 互斥解析、limit 1..=100、min_score 有限且 `[0,1]`、rerank 候选 ≥1、查询非空、glob 校验、content type/category/intent 解析、sub_queries 1..=10、子查询非空与 weight `(0,1]`）原样迁入这两个方法（纯校验不依赖 HTTP 模块，`validate_limit`/`validate_glob_patterns`/`validate_sub_queries_count` 的纯逻辑一并复制或迁移到 `cce-server-shared` 的 search 校验函数中并加单测）。
- HTTP `handle_search` 与 `handle_aggregated_search` 瘦身为直接调用上述方法并把 `Err(ErrorResponse)` 包成 `ApiResult::Error`。MCP `SearchArgs`/`AggregatedSearchArgs` 增加转换方法转成 `SearchRequest`/`AggregatedSearchRequest`（`project_path: None`），直接调同一 `execute_*_request`，删除 MCP 手写的解析/校验代码。MCP 成功响应直接序列化同一个 `SearchResponse`，键名统一为 `sources_used`，不再另写 `sources` JSON。
- `SearchResponse` 对单查询无意义的空聚合集合字段加 `skip_serializing_if`（如 `failed_sub_queries`、`sub_query_stats`），单查询执行结果中的 `sub_query_stats` 若为空自然省略。删除虚假的 `response_render_ms` 字段（同步删除 orchestrator `QueryStageTimings` 对应字段或仅 wire DTO 字段，视耦合范围选最小彻底做法并更新所有构造点与快照）。修正 `total` 的 doc 注释为“本次检索流程产出的结果数（受检索 limit 约束）”，真实截断前总量留待底层检索管线支持后再提供，不再写虚假承诺。
- 若 orchestrator `SearchResult` 未携带多实体名称列表，不伪造对齐的 `entity_names`：明确 `entity_names` 为“主命中实体名称（最多一个）”并修正注释，或基于 relation snapshot 解析全部 `entity_ids` 名称；选不改底层大结构、通过 snapshot 批量解析多实体名的方式补齐时确保缺失实体不静默错位（无法解析的名称跳过并同时提供 `stable_symbol_ids` 对应数组，或在无法一一对应时不输出 `entity_names`）。稳妥做法：仅当能解析全部 `entity_ids` 名称时输出 `entity_names`，否则保持空数组并在注释中说明与 `entity_ids` 一一对应。

### 第七步：MCP 结构化输出与字段同源

- 在 `mcp/src/handler/support.rs` 增加 `tool_success<T: Serialize>(&T)`（`serde_json::to_value` 构造 `structuredContent` 并保留等价 text block，序列化失败走内部错误而非 unwrap）与 `tool_failure_detail(code, message, details, hint)`（错误 JSON 的 `error` 对象字段与 HTTP `ErrorDetail` 完全同构：`code`、`message`、可选 `field`、`details`、`hint`，同时写入 `structured_content` 与 text block，设置 `is_error=true`）。`tool_failure`/`tool_failure_with_details` 改为调用该统一入口（`tool_failure_with_details` 参数改为 `serde_json::Value`）。
- 把 MCP handler 内所有 `CallToolResult::success(vec![ContentBlock::text(json!(...).to_string())])` 替换为 `tool_success(&payload)`（对已有 `Value` 直接传引用）。更新 `mcp/src/budget.rs::inject_budget`：同时把 `_budget` 写进 `structured_content` 的顶层对象（若存在），保持 text JSON 与 `structuredContent` 内容一致；缓存逻辑继续读 text JSON 不受影响。更新 budget 与 support 的单测。
- `entity_callees` / `entity_callers` 直接复用共享关系 DTO 或共享转换函数输出一致字段：调用行号字段统一 `call_line`（1-based，`edge.start_row + 1`）或同时返回明确的 `call_line`，并带 `relation_epoch`、`total`、`returned`、`relation_info`；`entity_callers` 补齐 `caller_file_path` 与 `call_line`；`call_chain` 输出与 HTTP `CallChainResponse` 同构（复用 `cce_api::models` 类型或相同字段名，含 `function_id` 规范稳定 ID、规范 `direction`、`total`）。
- `entity_detail` 直接返回 HTTP 同款 `FunctionDetailResponse` 结构（含规范 `id = stable_id`、1-based `start_line`/`end_line`、`relation_epoch` 与 `relation_info`）。
- `read_file` 参数 `offset` 改名 `start_line`（schema 与函数参数同步改，调用 `tools::read_file` 时传 `start_line`），消除与分页 offset 同名异义。
- `graph_tools.rs`：修正默认 depth/limit 注释与代码一致（2/2000），校验 `depth`/`limit` 范围，`term_operator` 若出现在 graph 工具也严格解析；图 ego 输出复用共享转换得到 `cce_api::models` 节点/边结构或共享 `convert_graph`（若 `convert_graph` 耦合 server 私有函数，把纯转换下沉到 `cce-server-shared` 的 graph 服务模块供 HTTP 与 MCP 共用），不再直接序列化域节点绕过校验。
- MCP 参数校验与错误结构单测：覆盖 `limit=0`/`101`、空 `sub_queries`、11 个 `sub_queries`、非法 glob、非法 fold `mode`、非法 `term_operator`、`read_file` 参数名变更、`structured_content` 存在且与 text JSON 一致。

### 第八步：CLI、`cce-client` 与桌面端同步

- `ClientError`：`Rejected` 和 `Unauthorized` 增加 `details: Option<serde_json::Value>`、`field: Option<String>`；`Unavailable` 增加 `code: Option<String>` 与 `details`（便于 5xx 排障）；提供 `details() -> Option<&serde_json::Value>`、`field() -> Option<&str>`；`symbol_candidates()` 直接 `serde_json::from_value(details.clone())` 不再二次解析字符串；`parse_error_body` 提取完整结构化字段。`transport.rs` builder 增加 `.connect_timeout(Duration::from_secs(15))`。
- `CliError` 的 `code` 改为 `String`，增加 `field: Option<String>`、`details: Option<serde_json::Value>`，派生/实现序列化使 `--format json` 的 stderr 直接输出与 HTTP 一致的 `ErrorResponse` 结构；`from_client` 原样透传服务端字符串 `code`、`field`、`details`（本地生成的输入错误才用 `INVALID_INPUT` 等常量），保留退出码语义。
- CLI `search query`：删除与全局 `-P` 冲突的局部 `project_id` 字段，`execute_with_client` 接收全局 `project_id: Option<i64>`，与 `project_path` 做运行时互斥校验（二者同时存在或都不存在时返回 `CliError::input` 明确提示，不再发给服务端触发 400），构造请求时 `project_id` 原样为 `Option<i64>`、`project_path` 单独可用。
- CLI `agg-search`：删除 `-p` 短参冲突，参数改为单个可重复 `--sub-query '<type>:<text[@weight]>'`（`type` 严格为 `bm25|vector|hybrid`）按命令行出现顺序构造 `Vec<SubQueryRequest>`，彻底消除分组重排；`split_weighted_query` 遇到含 `@` 但后缀不是合法 `(0,1]` 数值或文本为空时返回 `CliError::input` 错误；支持 `--format`（由 `cli.rs` 传 `self.format`）与全局 `self.project_id`（当 `cmd.project_id` 未传时补齐，`project_path` 存在时不强塞）。同步 `cli.rs` 测试与相关文档。
- 桌面端 `ClientError` 匹配与字面量构造处补齐新增字段；`tools_service`/`tools_view` 改用扁平响应类型与 compress `project_id`（从桌面端当前选中的项目上下文获取，若无选中项目则在发起请求前提示需要项目）。

### 第九步：OpenAPI、文档与验证

- 移除 `/api-docs/openapi.json` 的 `cfg(debug_assertions)` 限制，使 release 构建也提供当前二进制的 OpenAPI JSON；同步路由注释与路由测试（检查路由数与 OpenAPI 覆盖断言）。
- 刷新 `tools/openapi-codegen/openapi.json` 快照（按仓库测试支持的更新方式生成并复核 diff 仅包含预期 schema/状态码变化）。
- 修正 `docs/app/api/README.md` 和 `docs/app/api/cli-api-comparison.md` 的错误描述与过期端点/参数说明；在本文件末尾补“实施与验证记录”，如实记录实际执行的命令和结果。
- 运行 `cargo fmt --check`（或先 `cargo fmt` 再检查 diff 只触及本次文件，避免全仓格式化无关文件）、受影响 crate 的 `cargo check --all-targets`、`cargo test` 与 `cargo clippy --all-targets`，并尝试 `cce-desktop` 独立 workspace `cargo check`（若系统缺 GUI 原生依赖导致无法链接/编译，如实记录具体缺失依赖和已做静态核对）。

## 本轮明确不混入的超大改项（留作后续独立设计）

以下方向在评审报告中提出，但与本批正确性/契约修复耦合度低、单独改动面横跨数百文件与前端 TypeScript/GPUI 画布，为避免本补丁不可审阅或引入不可验证行为，本轮**不做**，在此登记边界：

1. **全站 URL 改前缀与资源路径重命名**（如 `/api/v1/projects/{id}/symbols/...` 替代 `/api/project/{id}/function/{id}`、删除 `keyword-search` 并入 `/search`、合并单查询与聚合查询端点）。本轮保留 `paths.rs` 现有路径，但消除同一路由内和 HTTP/MCP 间的语义分叉。
2. **删除所有成功 DTO 顶层的 `success: bool` 字段**。本轮统一为扁平 `ApiResult<T>` + 成功载荷（多数载荷自带 `success: true`），重点消除 `result`/`error` 内层壳和 200/`success:false` 传输失败；顶层 `success` 的全面移除留给独立 wire 精简任务。
3. **全面移除 wire 上的数字内部 `entity_id`** 与引入统一 `Span`/`source_location` 结构化坐标替换所有 `"L12"` 字符串。本轮修复行号基准、补 `stable_symbol_id`、消除外部节点魔法字符串和详情 `kind` 等核心断链，全量 DTO 坐标结构体重塑另起任务。
4. **融合检索的精确截断前 `total` 与深分页 `offset`**：需要召回层支持预截断计数，本轮先修正注释与 `returned` 一致性并补 `call_chain.total`。
5. **MCP 工具数量从 19 合并到 8~10 个、全量 `outputSchema` 声明与 wire DTO 的 `schemars::JsonSchema` 全量 derive**。本轮先把全部工具输出接入 `structuredContent`、强类型参数和同源校验/响应，工具合并与 `schemars` schema 声明作为下一步门面精简独立提交，避免 schema 注解与运行时再次手工分叉。
6. **所有关系/图分页接口的 `expected_relation_epoch` 跨快照固定参数**：本轮补齐响应中缺失的 `relation_epoch` 输出，统一请求侧快照 pin 语义需在存储/快照句柄层统一设计后推广。

## 验证基线命令

```shell
cargo fmt
cargo check -p cce-api -p cce-server-shared -p cce-server -p cce-mcp -p cce-client -p cce-cli --all-targets -j2
cargo test -p cce-api -p cce-server-shared -p cce-client -p cce-cli -p cce-mcp -p cce-server --lib -j2
cargo clippy -p cce-api -p cce-server-shared -p cce-server -p cce-mcp -p cce-client -p cce-cli --all-targets -j2 -- -D warnings
```

子模块检出保持主仓库 gitlink `12fba6f` 不变；通过纳入 `cce-llm-client` 兼容修复，干净仓库按上述命令可直接编译。

## 实施与验证记录

### 基线处理

- 按最终决定，直接删除 `cce-config::modules::TiktokenEncoding` 中 `P50kBase`、`P50kEdit`、`R50kBase` 三个老旧编码配置，不做任何兼容降级或映射；`cce-llm-client` 到 `llm-suite` 的编码转换仅保留 `O200kBase` 与 `Cl100kBase` 两个穷尽分支，与子模块 `12fba6f` 的新状态一致。
- 为在该固定子模块指针下满足 `TokenEstimationConfig` 的必填字段约束，仅在 `cce-llm-client` 初始化字面量中补 `image_low_detail_tokens: None`，不改动任何子模块源码与 gitlink 指针。
- `Cargo.lock` 仅新增 3 行依赖解析条目（`llm-suite-types` 两处与 `llm-suite-token` 的 `base64 0.23.1`），为 `12fba6f` 下解析所必需；`git submodule status` 确认全部子模块无 `+`/`-`/dirty 标记。

### 已完成的改动

- 第一步：压缩工具改项目相对路径与根目录沙箱校验、批量压缩补 `project_id` 与 `ApiResult` 错误响应；全局与项目配置响应脱敏；修复 `GraphNode.validate` 消息；新增 300 秒请求超时中间件与 10 MiB `DefaultBodyLimit`；自定义 `api::extract::{Json, Query, Path}` 统一输出 JSON 错误 envelope（保留 413）。
- 第二步：统一错误码与 HTTP 状态码映射（`INVALID_REQUEST`/`INVALID_INPUT`/`PARSE_ERROR` -> 400、`ENTITY_NOT_FOUND` -> 404、`TOOL_DISABLED` -> 403、`CONFLICT`/`AMBIGUOUS_SYMBOL` -> 409、`BUDGET_EXHAUSTED` -> 429、`SERVICE_UNAVAILABLE`/`INDEX_NOT_INITIALIZED`/`STORAGE_ERROR` -> 503、`REQUEST_TIMEOUT` -> 504、`QUERY_ERROR` -> 500）；`relation_error_parts` 透传原生 `details` 与 `hint`；`index_stats` 关系计数不可得与 `clear_index` 失败不再伪造成功数据。
- 第三至五步：收紧关系/图参数语义（规范 `direction`、1-based `call_line`、外部节点不伪造 `function_id`/`file_path`、`limit`/`depth`/`resolution`/`hub_percentile` 显式校验）；FTS `kinds` 下推到 `LIMIT` 前；`to_wire_graph` 下沉到共享服务；核心请求 DTO 加 `deny_unknown_fields`；修正响应字段注释与分类关系参数。
- 第六步：`SearchService::execute_single_request` / `execute_aggregated_request` 统一 HTTP 与 MCP 的校验、项目解析与响应渲染；删除虚假 `response_render_ms` 并明确 `total`/`entity_names` 语义。
- 第七步：MCP 输出统一走 `tool_success` / `structured_error` 同源 `ErrorResponse`；`read_file` 参数 `offset` 改 `start_line`；`graph_ego` 复用共享 wire DTO；`entity_callees`/`entity_callers`/`call_chain`/`entity_detail` 与 HTTP 字段同源。
- 第八步：`ClientError` 与 `CliError` 透传服务端 `code`/`details`/`field`/`hint`；CLI `search query` 消除全局 `-P` 遮蔽并运行时校验项目互斥；`agg-search` 改可重复 `--sub-query '<type>:<text[@weight]>'`；同步独立 workspace `cce-desktop` 的 DTO 扁平化与 `compress` 项目参数。
- 第九步：release 构建也提供 `/api-docs/openapi.json`；刷新默认与 admission 双 OpenAPI 快照，并重新生成 `frontend/src/lib/api/schema.d.ts` 与 `docs/app/server/*.md`；修正 `docs/app/api/README.md` 与 `docs/app/api/cli-api-comparison.md`。

### 实际执行的验证命令与结果

| 命令 | 结果 |
| --- | --- |
| `cargo fmt --all -- --check` | 通过（退出码 0） |
| `CARGO_BUILD_JOBS=2 cargo check --workspace --all-targets` | 通过（0 warning / 0 error） |
| `CARGO_BUILD_JOBS=2 cargo check -p cce-server --features admission --all-targets` | 通过（退出码 0） |
| `CARGO_BUILD_JOBS=2 cargo clippy -p cce-api -p cce-client -p cce-cli -p cce-server-shared -p cce-server -p cce-mcp --all-targets` | 通过（退出码 0）；本次引入的 4 处警告已清理，剩余 `result_large_err` 属 `ClientError`/`ErrorResponse` 体积的结构性既有告警，另有 `cce-parser` 既有 6 处告警，均未触及 |
| `CARGO_BUILD_JOBS=2 cargo test -p cce-server --tests --no-fail-fast` | 96 个测试全部通过（含 lib 23、`http_contract` 13、`http_entity_graph` 17、`metadata_backend_contract` 3、`http_storage_search` 39 等） |
| `CARGO_BUILD_JOBS=2 cargo test --lib -p cce-config -p cce-llm-client -p cce-server-shared -p cce-cli` 与 `cargo test -p cce-cli` | `cce-config` 180、`cce-llm-client` 32、`cce-server-shared` 106、`cce-cli` 38 全部通过；其余受影响 crate lib 测试：`cce-api` 4、`cce-client` 18、`cce-mcp` 38、`cce-storage-metadb-sqlite` 81 全部通过 |
| `CCE_REFRESH_OPENAPI=1` 刷新双快照后运行 `cargo test -p cce-server --lib` | 默认与 admission 构建下 `openapi_snapshot_matches`、`routes_match_openapi_paths` 均通过 |
| `tools/openapi-codegen` 下 `npm run gen`；`python3 docs/app/server/generate-api-list.py` | 重新生成 `frontend/src/lib/api/schema.d.ts` 与 `docs/app/server/*.md`（98 operations / 17 tags） |

### 验证边界

- PostgreSQL 后端契约测试在未设置 `CCE_TEST_PG_URL` 时自动跳过，SQLite 分支的 `kinds` 下推与项目隔离回归已通过。
- 独立 workspace `cce-desktop` 的 `cargo check` 在本沙箱被第三方依赖的工具链特性要求阻塞：`gpui-pre-macros 0.3.15` 使用 `trim_prefix`（`trim_prefix_suffix`）、`gpui-pre 0.3.15` 使用 `std::mem::DropGuard`（`drop_guard`），当前沙箱 `rustc 1.99.1` 未开放这两个标准库特性，报错发生在第三方 crate 编译阶段而非桌面端代码。未修改桌面端依赖或第三方源码以绕过；已对该 workspace 本次修改的全部 10 个文件执行 `rustfmt --edition 2024 --check` 通过，并逐一核对其引用的 DTO 字段与 `cce-api`、`cce-client` 定义一致。

### 补丁交付

基于 git 变更（含新增文件、不含子模块 gitlink）生成 `/workspace/code-context-engine-query-api-fix.patch`，并在干净 HEAD 检出上用 `git apply --check` 验证通过；可在本地原始检出根目录执行 `git apply --binary /workspace/code-context-engine-query-api-fix.patch` 应用。
