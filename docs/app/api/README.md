# API 文档

本文档描述了 Code Context Engine 提供的所有 HTTP API 接口。

## 注意

面向已索引项目的接口均使用项目作用域：REST 路径参数用 `{project_id}`，查询与 JSON 请求体使用 `project_id`（必填正整数）。线协议不再接受 `project_path`；只持有项目根目录路径的调用方（如 CLI）需先在本地解析为项目 ID，再发起请求。部分工具家族（parse、summary、fold、diagnose 等）为无状态端点，不需要 `project_id`。

## 概述

Code Context Engine 提供了一组 RESTful API，用于代码索引、搜索、查询和管理。API 服务器基于 Axum 框架实现。归属分三段：handler 只做线参数解码、校验与错误映射，跨传输共用的用例在 `cce-server-shared` 的应用服务层，索引与查询的流程编排在 `cce-orchestrator`。`cce-api` 是路径模板与 DTO 的唯一契约源。

## 基础信息

- **协议**: HTTP/1.1
- **数据格式**: JSON
- **字符编码**: UTF-8
- **基础路径**: `/api`

## API 分类

### 1. 索引操作 (Index Operations)

全局索引端点已收编到项目作用域。先创建或选定项目，再触发索引。

- [POST /api/project/{project_id}/index](./project.md#post-apiprojectproject_idindex) - 执行项目全量索引（响应为 `IndexResponse`）
- [POST /api/project/{project_id}/index/incremental](./index.md) - 增量索引
- [POST /api/tools/parse](./index.md) - 解析单个文件（无状态，响应实体以 `ordinal` 标识本地序号）

### 2. 搜索查询 (Search)

- [POST /api/search](./search.md#post-apisearch) - 混合/向量/BM25 搜索，`query_type` 为 `vector`/`bm25`/`hybrid` 枚举
- [POST /api/search/aggregated](./aggregated-search.md#post-apisearchaggregated) - 多查询并行检索
- [POST /api/search/keyword](./tools.md) - 关键词搜索（原 `/api/tools/keyword-search`，`top_n` 已更名 `limit`）
- [POST /api/search/entities](./entity-search.md) - 实体全文搜索（原 `/api/entities/search`）
- [POST /api/search/files](./search.md) - 项目路径模糊搜索（与 MCP `file_search` 共用 DTO）

### 3. 项目文件读取 (File Access)

- [GET /api/project/{project_id}/file/content](./tools.md) - 有界、行号化的项目文件窗口读取（对应 MCP `read_file`）
- [GET /api/project/{project_id}/file/outline](./tools.md) - 单文件符号大纲（对应 MCP `file_outline`）

### 4. 实体查询 (Entity Queries)

- [GET /api/project/{project_id}/function/{id}](./entity.md#get-apiprojectproject_idfunctionid) - 获取函数详情
- [GET /api/project/{project_id}/function/{id}/calls](./entity.md#get-apiprojectproject_idfunctionidcalls) - 获取函数调用关系
- [GET /api/project/{project_id}/function/{id}/callers](./entity.md#get-apiprojectproject_idfunctionidcallers) - 获取函数被调用关系
- [GET /api/project/{project_id}/call-chain/{id}](./entity.md#get-apiprojectproject_idcall-chainid) - 获取调用链（方向为 `out`/`in`）
- [GET /api/project/{project_id}/call-path](./entity.md#get-apiprojectproject_idcall-path) - 查询调用路径
- [GET /api/project/{project_id}/class/{id}/inheritance](./entity.md#get-apiprojectproject_idclassidinheritance) - 获取类继承关系
- [GET /api/project/{project_id}/class/{id}/implementations](./entity.md#get-apiprojectproject_idclassidimplementations) - 获取类实现关系
- [GET /api/project/{project_id}/relations/classification/stats](./entity.md) - 关系分类统计
- [GET /api/project/{project_id}/relations/classification/{classification}](./entity.md) - 按分类查询关系

### 4.1 图遍历与分析 (Graph)

- 统一前缀 `/api/project/{project_id}/graph/`，包含 `ego`、`path`、`subgraph`、`components`、`communities`、`export`、`impact`、`entity-impact`、`cycles`、`structural`、`module` 及 `contract/*` 端点，详见 [graph.md](./graph.md)。

### 5. 存储管理 (Storage Management)

- [DELETE /api/project/{project_id}/index](./storage.md) - 清空项目索引
- [DELETE /api/project/{project_id}/index/file/{path}](./storage.md) - 删除文件索引
- [DELETE /api/project/{project_id}/index/entity/{id}](./storage.md) - 删除实体
- [DELETE /api/project/{project_id}/index/batch](./storage.md) - 批量删除
- [GET /api/project/{project_id}/index/stats](./storage.md) - 获取索引统计
- [GET /api/storage/status](./storage.md) - 获取实例级后端组件状态（全局端点）

### 6. 项目管理 (Project Management)

- [POST /api/project](./project.md) - 创建项目
- [GET /api/project](./project.md) - 列出所有项目
- [GET /api/project/{project_id}](./project.md) - 获取项目详情
- [PUT /api/project/{project_id}](./project.md) - 更新项目
- [DELETE /api/project/{project_id}](./project.md) - 删除项目
- [GET /api/project/{project_id}/dead-letters](./project.md) - 死信列表
- [POST /api/project/{project_id}/dead-letters/retry](./project.md) - 重试死信文件
- [POST /api/project/{project_id}/dead-letters/acknowledge](./project.md) - 确认死信
- [GET /api/project/{project_id}/llm/overview](./project.md) - 项目 LLM 概览
- [PUT /api/project/{project_id}/llm/config](./project.md) - 更新项目 LLM 配置
- [POST /api/project/{project_id}/llm/test](./project.md) - 测试项目 LLM 连通性

### 7. 文件摘要 (File Summary)

- [POST /api/tools/summary](./summary.md#post-apitoolssummary) - 生成文件摘要（原 `/api/summary`，无状态）

### 8. 热重载 (Hot Reload)

- [POST /api/project/{project_id}/watch/start](./watch.md#post-apiprojectproject_idwatchstart) - 启动文件监视
- [POST /api/project/{project_id}/watch/stop](./watch.md#post-apiprojectproject_idwatchstop) - 停止文件监视
- [GET /api/project/{project_id}/watch/status](./watch.md#get-apiprojectproject_idwatchstatus) - 获取监视状态

### 9. 配置与 Wiki (Configuration and Wiki)

- [GET /api/config](./config-reload.md) - 获取全局配置（敏感字段已脱敏）
- [POST /api/config/reload](./config-reload.md) - 全局配置重载
- [GET /api/config/validate](./config-reload.md) - 校验全局配置
- [GET /api/project/{project_id}/wiki/context](./index.md) - 导出项目 Wiki 上下文
- [POST /api/project/{project_id}/wiki/diff](./index.md) - 计算 Wiki 差异
- [GET /api-docs/openapi.json](./README.md) - 当前服务 OpenAPI 文档（debug 与 release 均提供）

### 10. 工具 API (Tools)

- [POST /api/tools/compress](./tools.md#post-apitoolscompress) - 压缩代码（`entities` 为类型化 DTO，无 `groups`）
- [POST /api/tools/compress/batch](./tools.md#post-apitoolscompressbatch) - 批量压缩
- [POST /api/tools/diagnose](./tools.md#post-apitoolsdiagnose) - 诊断代码
- [POST /api/tools/fold](./tools.md#post-apitoolsfold) - 折叠文件骨架（无状态）
- [POST /api/tools/fold/batch](./tools.md#post-apitoolsfoldbatch) - 批量折叠文件骨架（无状态）
- [POST /api/tools/symbols](./tools.md#post-apitoolssymbols) - 获取符号信息
- [POST /api/tools/references](./tools.md#post-apitoolsreferences) - 查找引用
- [POST /api/tools/definition](./tools.md#post-apitoolsdefinition) - 跳转到定义

定位类工具响应附稳定符号 id，可直接作为实体与图查询的 seed。

### 11. 指标导出 (Metrics)

- [GET /api/metrics](./metrics.md#get-apimetrics) - Prometheus 格式指标（明示例外，保持原文）
- [GET /api/metrics/json](./metrics.md#get-apimetricsjson) - JSON 格式指标（`ApiResult` 信封）
- [GET /api/metrics/history](./metrics-history.md#get-apimetricshistory) - 查询历史指标
- [DELETE /api/metrics/cleanup](./metrics-history.md#delete-apimetricscleanup) - 清理历史指标

### 12. 健康监控与运维 (Health and Operations)

- [GET /api/health](./health.md#get-apihealth) - 统一健康检查
- [GET /api/health/qdrant](./health.md#get-apihealthqdrant) - Qdrant 详细诊断
- [GET /api/health/embedding](./health.md) - Embedding 服务健康
- [GET /api/health/bm25](./health.md#get-apihealthbm25) - BM25 索引健康
- [GET /api/retry-queue](./health.md#get-apiretry-queue) - 重试队列状态
- [GET /api/retry-queue/dead](./health.md) - 重试队列死信列表
- [DELETE /api/retry-queue/dead](./health.md) - 清理重试队列死信
- [POST /api/retry-queue/process](./health.md#post-apiretry-queueprocess) - 手动触发重试处理
- [DELETE /api/retry-queue](./health.md#delete-apiretry-queue) - 清空重试队列
- [GET /api/admission/stats](./index.md) - 准入统计（admission 构建）

### 13. 控制台日志与采集 (Logs and Ingest)

- 控制台日志家族（`/api/logs`、`/api/logs/files`、`/api/logs/rotate`、`/api/logs/config`、`/ws/logs`）在契约内，详见 [console-api.md](../server/console-api.md)；二进制下载与 WebSocket 帧为明示例外。
- admission 构建下的采集端点为 `POST /api/project/{project_id}/ingest/manifest`、`/batch`、`/commit`、`/event`。

## 通用响应格式

成功响应直接返回业务 DTO，**没有 `data` 包装层，也没有顶层 `success` 布尔**。成功与否由 HTTP 状态码判定（2xx 为成功，MCP 侧由工具结果的 `isError` 判定）。

列表型响应统一平铺 `total`（未知时为 `null`，表示后端不提供过滤前总数）、`returned`（本次返回条目数）与 `truncated`（结果可能被截断）三个元信息字段；图浏览型响应保留领域总量字段（`total_nodes`、`total_edges` 等）并补 `truncated`。关系相关响应平铺 `relation_epoch`，仅在快照过期时附带 `relation_info`。

```json
{
  "total": null,
  "returned": 12,
  "truncated": false,
  "items": []
}
```

### 错误响应

所有非 2xx 业务与参数错误统一返回 `ErrorResponse` JSON（`Content-Type: application/json`），HTTP 状态码与错误码一致：

```json
{
  "success": false,
  "error": {
    "code": "AMBIGUOUS_SYMBOL",
    "message": "Seed 'main' matches multiple symbols",
    "details": [
      { "stable_id": "sym_...", "file_path": "src/main.rs", "scoped_name": "main" }
    ],
    "hint": "Pass a stable_id or a more specific file#symbol seed"
  }
}
```

- `details` 为原生 JSON 值（对象、数组或字符串），不是二次编码的 JSON 字符串，可省略。
- `field` 与 `hint` 为可选字段，分别标识出错的参数/位置与修正建议。
- JSON 语法错误、未知字段、查询参数类型错误、路径参数解析错误同样返回上述 JSON 结构，而不是纯文本。
- 非 WebSocket API 路由默认请求体上限为 10 MiB（超限返回 HTTP 413），单请求超时为 300 秒（超时返回 HTTP 504 与 `REQUEST_TIMEOUT`）。

## 错误代码与 HTTP 状态码

| 错误代码 | HTTP 状态码 | 描述 |
| --- | --- | --- |
| `INVALID_REQUEST` / `INVALID_INPUT` / `PARSE_ERROR` | 400 | 参数格式、类型、范围或组合非法 |
| `ENTITY_NOT_FOUND` | 404 | 指定的实体、符号种子或项目不存在 |
| `TOOL_DISABLED` | 403 | 工具被当前配置或 profile 禁用 |
| `CONFLICT` / `AMBIGUOUS_SYMBOL` | 409 | 状态冲突或符号种子匹配到多个候选（候选在 `error.details`） |
| `BUDGET_EXHAUSTED` | 429 | 预算耗尽 |
| `SERVICE_UNAVAILABLE` / `INDEX_NOT_INITIALIZED` / `STORAGE_ERROR` | 503 | 索引/关系快照不可用或存储后端失败 |
| `QUERY_ERROR` / `INTERNAL_ERROR` | 500 | 查询执行或服务内部错误 |
| `REQUEST_TIMEOUT` | 504 | 请求超过服务端时间预算 |

## 性能考虑

- 搜索和查询操作通常立即返回
- 建议使用分页限制结果数量；无法给出过滤前总数的端点以 `total: null` 如实表达
- 热重载功能会持续消耗系统资源
