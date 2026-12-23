# HTTP API 与 CLI 命令对照

本文对照当前仓库的 HTTP 路由（`crates/app/cce-api/src/paths.rs`、`cce-server/src/api/router.rs`）与 CLI 子命令（`crates/app/cce-cli/src/commands/`）。所有 CLI 命令通过 `cce-client` 调用 HTTP 接口，支持全局 `-P/--project-id`、`-f/--format`（`table`/`json`/`plain`）与 `-v/--verbose`（生命周期本地命令除外）。

> 本文已于 2026-12-23 按查询 API 契约整改同步，替换旧版中已失效的 `:id` 路径写法、`hierarchical/summary` 查询类型以及“实体搜索、项目配置、指标历史未实现”等过期结论。

## 1. 项目管理

| HTTP 端点 | CLI 命令 | CLI 实现文件 |
| --- | --- | --- |
| `POST /api/project` | `project create` | [project.rs](../../../crates/app/cce-cli/src/commands/project.rs) |
| `GET /api/project` | `project list` | 同上 |
| `GET /api/project/{project_id}` | `project get` | 同上 |
| `PUT /api/project/{project_id}` | `project update` | 同上 |
| `DELETE /api/project/{project_id}` | `project delete` | 同上 |
| `POST /api/project/{project_id}/index` | `project index` | 同上 |
| `POST /api/project/{project_id}/reload` | `project reload` | 同上 |
| `PUT /api/project/{project_id}/config` | `project config` | 同上 |

## 2. 索引操作

| HTTP 端点 | CLI 命令 | CLI 实现文件 |
| --- | --- | --- |
| `POST /api/index` | `index run` | [index.rs](../../../crates/app/cce-cli/src/commands/index.rs) |
| `POST /api/index/incremental` | `index incremental` | 同上 |
| `POST /api/parse` | `index parse` | 同上 |

## 3. 搜索查询

| HTTP 端点 | CLI 命令 | CLI 实现文件 |
| --- | --- | --- |
| `POST /api/search` | `search query` | [search.rs](../../../crates/app/cce-cli/src/commands/search.rs) |
| `POST /api/search/aggregated` | `agg-search` | [agg_search.rs](../../../crates/app/cce-cli/src/commands/agg_search.rs) |
| `POST /api/entities/search` | `entity search` | [entity.rs](../../../crates/app/cce-cli/src/commands/entity.rs) |

**参数与行为要点**：

- 单一搜索的 `query_type` 仅支持 `vector`、`bm25`、`hybrid`（默认 `hybrid`）。
- `search query` 使用全局 `-P/--project-id` 或 `--project-path` 指定项目，二者互斥且必须提供其一；子命令不再声明重复的局部 `-P`。
- `agg-search` 使用可重复的 `--sub-query '<type>:<text[@weight]>'`（`type` 为 `bm25`、`vector` 或 `hybrid`，`weight` 在 `(0, 1]` 内），按命令行书写顺序组装子查询，数量 1..=10；非法权重直接报输入错误（退出码 2）。
- 支持的过滤与调优参数：`limit`（1..=100）、`min_score`（`[0, 1]`）、`directory_prefix`、`include_patterns`/`exclude_patterns`（glob）、`exclude_content_types`（仅 `test`、`generated`、`dependency`）、`include_categories`/`exclude_categories`、`enable_rerank`、`rerank_max_candidates`、`query_intent`（仅影响服务端开启意图权重时的融合权重）、`expand`（关系扩展开关）。请求带未知字段会被服务端以 400 `INVALID_REQUEST` 拒绝。
- HTTP、MCP 与 CLI 搜索共用 `SearchService::execute_single_request` / `execute_aggregated_request`，响应统一为 `SearchResponse`（`sources_used`、`total`、`returned`）。

## 4. 实体与关系查询

| HTTP 端点 | CLI 命令 |
| --- | --- |
| `GET /api/project/{project_id}/function/{id}` | `entity function` |
| `GET /api/project/{project_id}/function/{id}/calls` | `entity calls` |
| `GET /api/project/{project_id}/function/{id}/callers` | `entity callers` |
| `GET /api/project/{project_id}/call-chain/{id}` | `entity call-chain` |
| `GET /api/project/{project_id}/call-path` | `entity call-path` |
| `GET /api/project/{project_id}/class/{id}/inheritance` | `entity inheritance` |
| `GET /api/project/{project_id}/class/{id}/implementations` | `entity implementations` |

CLI 实现文件：[entity.rs](../../../crates/app/cce-cli/src/commands/entity.rs)。要点：

- `id` 或种子参数支持稳定符号 ID（推荐）或名称种子；名称匹配到多个符号时服务端返回 HTTP 409 `AMBIGUOUS_SYMBOL`，`error.details` 为候选数组。
- 直接 `calls`/`callers` 使用 `DirectCallsQueryParams`（`offset`、`limit` 1..=200、`domains`、`include_external` 默认 `false` 等），不含 `max_depth`；`call-chain` 的 `direction` 仅接受 `forward` 或 `backward`（默认 `forward`）。
- 返回的函数/实体 ID 为解析后的稳定 ID；行号为 1-based；外部目标 `function_id`/`file_path` 可为 `null` 并带 `is_external: true`。

## 5. 图遍历与分析

图接口位于 `/api/project/{project_id}/graph/` 下，CLI 对应 `graph <subcommand>`（[graph/](../../../crates/app/cce-cli/src/commands/graph/)）：

| 子路径 | CLI 子命令 | 备注 |
| --- | --- | --- |
| `ego` | `graph ego` | `direction` 仅 `in`/`out`/`both`，`depth` ≥ 1（默认 2），`limit` ≥ 1（默认 2000） |
| `path` | `graph path` | `max_depth` ≥ 1 |
| `subgraph` | `graph subgraph` | `ids` 1..=200 个稳定符号 ID |
| `components` | `graph components` | 分页 `limit` 1..=5000 |
| `communities` | `graph communities` | `resolution` > 0，`--hub-percentile` 为可选数值 `[0, 100)` |
| `export` | `graph export` | `limit` 1..=10000 |
| `impact` / `entity-impact` / `cycles` / `structural` / `module` | 同名 `graph` 子命令 | `structural` 的 `direction` 为 `in` 或 `out` |

## 6. 存储管理

| HTTP 端点 | CLI 命令 |
| --- | --- |
| `DELETE /api/index` | `storage clear` |
| `DELETE /api/index/file/{path}` | `storage delete-file` |
| `DELETE /api/index/entity/{id}` | `storage delete-entity` |
| `DELETE /api/index/batch` | `storage batch-delete` |
| `GET /api/index/stats` | `storage stats` |
| `GET /api/storage/status` | `storage status` |

CLI 实现文件：[storage.rs](../../../crates/app/cce-cli/src/commands/storage.rs)。注意：

- `clear` 若任一后端清理失败返回 HTTP 503 `SERVICE_UNAVAILABLE`，各后端结果位于 `error.details.backends`。
- `stats` 在关系快照不可用时返回 HTTP 503 `SERVICE_UNAVAILABLE`，不再把实体/关系计数静默显示为 0。

## 7. 工具 API

| HTTP 端点 | CLI 命令 | 备注 |
| --- | --- | --- |
| `POST /api/tools/compress` | `tools compress` | 请求需 `project_id` 与**项目相对路径** `file_path`，返回扁平 `CompressResult` |
| `POST /api/tools/compress/batch` | `tools batch-compress` | 请求需 `project_id`，失败项 `error` 为结构化 `ErrorDetail` |
| `POST /api/tools/diagnose` | `tools diagnose` | 返回扁平 `DiagnoseResult`（`language`、`is_valid`、`diagnostics`） |
| `POST /api/tools/fold` | `tools fold` | 返回 `FoldResponse`，`mode` 仅 `detailed`/`minimal` |
| `POST /api/tools/fold/batch` | `tools fold-batch` | 整批参数非法返回非 200 错误 |
| `POST /api/tools/keyword-search` | `tools keyword` | 返回 `KeywordSearchResult`（`query`、`returned`、`results`） |
| `POST /api/tools/symbols` | `tools symbols` | 业务字段 `results`/`success_count`/`fail_count` 平铺在顶层 |
| `POST /api/tools/references` | `tools references` | 业务字段 `total_count`/`references` 等平铺在顶层 |
| `POST /api/tools/definition` | `tools definition` | 业务字段 `definitions` 平铺在顶层 |

实现文件位于 [tools/](../../../crates/app/cce-cli/src/commands/tools/) 与 [batch_compress.rs](../../../crates/app/cce-cli/src/commands/batch_compress.rs)。

## 8. 指标、摘要、监视与配置

| HTTP 端点 | CLI 命令 |
| --- | --- |
| `POST /api/summary` | `summary generate` |
| `POST /api/project/{project_id}/watch/start` | `watch start` |
| `POST /api/project/{project_id}/watch/stop` | `watch stop` |
| `GET /api/project/{project_id}/watch/status` | `watch status` |
| `GET /api/metrics` | `metrics prometheus` |
| `GET /api/metrics/json` | `metrics json` |
| `GET /api/metrics/history` | `metrics history` |
| `DELETE /api/metrics/cleanup` | `metrics cleanup` |
| `POST /api/config/reload` | `config reload` |

## 9. CLI 特有的本地能力

- `server` / `mcp`：本地进程生命周期管理，不经过远程业务 API。
- `status`：组合健康检查与存储状态接口展示整体状态。
- 错误输出：`--format json` 时 CLI 在 **stderr** 输出与 HTTP `ErrorResponse` 同构的 JSON（保留服务端 `code`、`message`、`details`、`field`、`hint`），stdout 仅用于成功结果。
