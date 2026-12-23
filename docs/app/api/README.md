# API 文档

本文档描述了 Code Context Engine 提供的所有 HTTP API 接口。

## 注意

面向已索引项目的接口都需要指定项目范围：REST 路径参数使用 `{project_id}`，查询接口使用 `project_id`（或部分接口支持的 `project_path`），JSON 请求体使用 `project_id`。`project_id` 与 `project_path` 互斥，不能同时传入。

## 概述

Code Context Engine 提供了一组 RESTful API，用于代码索引、搜索、查询和管理。API 服务器基于 Axum 框架实现。归属分三段：handler 只做线参数校验与响应映射，跨传输共用的用例在 `cce-server-shared` 的应用服务层，索引与查询的流程编排在 `cce-orchestrator`。

## 基础信息

- **协议**: HTTP/1.1
- **数据格式**: JSON
- **字符编码**: UTF-8
- **基础路径**: `/api`

## API 分类

### 1. 索引操作 (Index Operations)

- [POST /api/index](./index.md#post-apiindex) - 执行完整索引
- [POST /api/index/incremental](./index.md#post-apiindexincremental) - 增量索引
- [POST /api/parse](./index.md#post-apiparse) - 解析单个文件

### 2. 搜索查询 (Search)

- [POST /api/search](./search.md#post-apisearch) - 执行搜索查询
- [POST /api/search/aggregated](./aggregated-search.md#post-apisearchaggregated) - 多查询并行检索

### 3. 实体查询 (Entity Queries)

- [GET /api/project/{project_id}/function/{id}](./entity.md#get-apiprojectproject_idfunctionid) - 获取函数详情
- [GET /api/project/{project_id}/function/{id}/calls](./entity.md#get-apiprojectproject_idfunctionidcalls) - 获取函数调用关系
- [GET /api/project/{project_id}/function/{id}/callers](./entity.md#get-apiprojectproject_idfunctionidcallers) - 获取函数被调用关系
- [GET /api/project/{project_id}/call-chain/{id}](./entity.md#get-apiprojectproject_idcall-chainid) - 获取调用链
- [GET /api/project/{project_id}/call-path](./entity.md#get-apiprojectproject_idcall-path) - 查询调用路径
- [GET /api/project/{project_id}/class/{id}/inheritance](./entity.md#get-apiprojectproject_idclassidinheritance) - 获取类继承关系
- [GET /api/project/{project_id}/class/{id}/implementations](./entity.md#get-apiprojectproject_idclassidimplementations) - 获取类实现关系
- [POST /api/entities/search](./entity-search.md#post-apientitiessearch) - 实体全文搜索（FTS5）
- [GET /api/project/{project_id}/relations/classification/stats](./entity.md) - 关系分类统计
- [GET /api/project/{project_id}/relations/classification/{classification}](./entity.md) - 按分类查询关系

### 5.1 图遍历与分析 (Graph)

- 统一前缀 `/api/project/{project_id}/graph/`，包含 `ego`、`path`、`subgraph`、`components`、`communities`、`export`、`impact`、`entity-impact`、`cycles`、`structural`、`module` 及 `contract/*` 端点，详见 [graph.md](./graph.md)。

### 4. 存储管理 (Storage Management)

- [DELETE /api/index](./storage.md) - 清空索引
- [DELETE /api/index/file/{path}](./storage.md) - 删除文件索引
- [DELETE /api/index/entity/{id}](./storage.md) - 删除实体
- [DELETE /api/index/batch](./storage.md) - 批量删除
- [GET /api/index/stats](./storage.md) - 获取索引统计
- [GET /api/storage/status](./storage.md) - 获取存储状态

### 5. 项目管理 (Project Management)

- [POST /api/project](./project.md) - 创建项目
- [GET /api/project](./project.md) - 列出所有项目
- [GET /api/project/{project_id}](./project.md) - 获取项目详情
- [PUT /api/project/{project_id}](./project.md) - 更新项目
- [DELETE /api/project/{project_id}](./project.md) - 删除项目
- [POST /api/project/{project_id}/index](./project.md) - 索引项目
- [POST /api/project/{project_id}/reload](./project-config.md) - 重新加载配置
- [PUT /api/project/{project_id}/config](./project-config.md) - 更新项目配置

### 6. 文件摘要 (File Summary)

- [POST /api/summary](./summary.md#post-apisummary) - 生成文件摘要

### 7. 热重载 (Hot Reload)

- [POST /api/project/{project_id}/watch/start](./watch.md#post-apiprojectproject_idwatchstart) - 启动文件监视
- [POST /api/project/{project_id}/watch/stop](./watch.md#post-apiprojectproject_idwatchstop) - 停止文件监视
- [GET /api/project/{project_id}/watch/status](./watch.md#get-apiprojectproject_idwatchstatus) - 获取监视状态

### 8. 配置管理 (Configuration Management)

- [GET /api/config](./config-reload.md) - 获取全局配置（敏感字段已脱敏）
- [POST /api/config/reload](./config-reload.md) - 全局配置重载
- [GET /api-docs/openapi.json](./README.md) - 当前服务 OpenAPI 文档（debug 与 release 均提供）

### 9. 工具 API (Tools)

- [POST /api/tools/compress](./tools.md#post-apitoolscompress) - 压缩代码
- [POST /api/tools/compress/batch](./tools.md#post-apitoolscompressbatch) - 批量压缩
- [POST /api/tools/diagnose](./tools.md#post-apitoolsdiagnose) - 诊断代码
- [POST /api/tools/fold](./tools.md#post-apitoolsfold) - 折叠文件骨架（无状态）
- [POST /api/tools/fold/batch](./tools.md#post-apitoolsfoldbatch) - 批量折叠文件骨架（无状态）
- [POST /api/tools/keyword-search](./tools.md#post-apitoolskeyword-search) - 关键词搜索
- [POST /api/tools/symbols](./tools.md#post-apitoolssymbols) - 获取符号信息
- [POST /api/tools/references](./tools.md#post-apitoolsreferences) - 查找引用
- [POST /api/tools/definition](./tools.md#post-apitoolsdefinition) - 跳转到定义

### 10. 指标导出 (Metrics)

- [GET /api/metrics](./metrics.md#get-apimetrics) - Prometheus 格式指标
- [GET /api/metrics/json](./metrics.md#get-apimetricsjson) - JSON 格式指标
- [GET /api/metrics/history](./metrics-history.md#get-apimetricshistory) - 查询历史指标
- [DELETE /api/metrics/cleanup](./metrics-history.md#delete-apimetricscleanup) - 清理历史指标

### 11. 健康监控 (Health)

- [GET /api/health](./health.md#get-apihealth) - 统一健康检查
- [GET /api/health/qdrant](./health.md#get-apihealthqdrant) - Qdrant 详细诊断
- [GET /api/health/embedding](./health.md) - Embedding 服务健康
- [GET /api/health/bm25](./health.md#get-apihealthbm25) - BM25 索引健康

### 12. 重试队列管理 (Retry Queue)

- [GET /api/retry-queue](./health.md#get-apiretry-queue) - 重试队列状态
- [POST /api/retry-queue/process](./health.md#post-apiretry-queueprocess) - 手动触发重试处理
- [DELETE /api/retry-queue](./health.md#delete-apiretry-queue) - 清空重试队列

## 通用响应格式

成功响应直接返回业务 DTO，**没有额外的 `data` 包装层**。多数成功 DTO 带有 `success: true`，部分纯结果 DTO（如 `CompressResult`、`DiagnoseResult`、`KeywordSearchResult`）直接返回业务字段：

```json
{
  "success": true,
  "total": 12,
  "returned": 12,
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
- JSON 语法错误、查询参数类型错误、路径参数解析错误同样返回上述 JSON 结构，而不是纯文本。
- 非 WebSocket API 路由默认请求体上限为 10 MiB（超限返回 HTTP 413），单请求超时为 300 秒（超时返回 HTTP 504 与 `REQUEST_TIMEOUT`）。

## 错误代码与 HTTP 状态码

| 错误代码 | HTTP 状态码 | 描述 |
| --- | --- | --- |
| `INVALID_REQUEST` / `INVALID_INPUT` / `PARSE_ERROR` | 400 | 参数格式、类型、范围或组合非法 |
| `ENTITY_NOT_FOUND` | 404 | 指定的实体、符号种子或项目路径不存在 |
| `TOOL_DISABLED` | 403 | 工具被当前配置或 profile 禁用 |
| `CONFLICT` / `AMBIGUOUS_SYMBOL` | 409 | 状态冲突或符号种子匹配到多个候选（候选在 `error.details`） |
| `BUDGET_EXHAUSTED` | 429 | 预算耗尽 |
| `SERVICE_UNAVAILABLE` / `INDEX_NOT_INITIALIZED` / `STORAGE_ERROR` | 503 | 索引/关系快照不可用或存储后端失败 |
| `QUERY_ERROR` / `INTERNAL_ERROR` | 500 | 查询执行或服务内部错误 |
| `REQUEST_TIMEOUT` | 504 | 请求超过服务端时间预算 |

## 性能考虑

- 搜索和查询操作通常立即返回
- 建议使用分页限制结果数量
- 热重载功能会持续消耗系统资源
