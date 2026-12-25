# 搜索 API

## POST /api/search

执行代码搜索查询。`query_type` 只表示召回通道，融合权重由服务端依据查询决定；线协议不再接受 `query_intent` 与 `project_path`。

### 请求

**方法**: `POST`

**Content-Type**: `application/json`

**请求体**:

```json
{
  "project_id": 1,
  "query": "function to parse file",
  "query_type": "hybrid",
  "limit": 10,
  "min_score": 0.5,
  "directory_prefix": "src/",
  "exclude_patterns": ["test_*"],
  "include_patterns": ["*"],
  "exclude_content_types": ["test", "generated"],
  "include_categories": ["code"],
  "exclude_categories": [],
  "enable_rerank": null,
  "rerank_max_candidates": null,
  "expand": null
}
```

**请求字段**:

| 字段 | 类型 | 必填 | 默认值 | 描述 |
|-----|------|------|--------|------|
| `project_id` | number | **是** | - | 项目 ID，必须为正整数 |
| `query` | string | **是** | - | 查询文本 |
| `query_type` | `SearchChannel` | 否 | `"hybrid"` | 召回通道枚举：`vector`、`bm25`、`hybrid` |
| `limit` | number | 否 | `10` | 返回条数，范围 `1..=100` |
| `min_score` | number? | 否 | - | 最小统一分数 |
| `directory_prefix` | string? | 否 | - | 目录前缀过滤 |
| `exclude_patterns` | string[] | 否 | `[]` | 排除模式 |
| `include_patterns` | string[] | 否 | `[]` | 包含模式 |
| `exclude_content_types` | string[] | 否 | `[]` | 排除的内容类型（`test`、`generated`、`dependency`） |
| `include_categories` | string[] | 否 | `[]` | 仅包含的文件类别（`code`、`config`、`documentation`、`schema`、`other`） |
| `exclude_categories` | string[] | 否 | `[]` | 排除的文件类别 |
| `enable_rerank` | boolean? | 否 | 项目配置 | 单次重排开关覆盖 |
| `rerank_max_candidates` | number? | 否 | 项目配置 | 单次重排候选数覆盖 |
| `expand` | boolean? | 否 | 项目配置 | 是否附带调用图邻居扩展 |

非法 `query_type` 在解码层直接拒绝，不静默回退。请求体启用 `deny_unknown_fields`，未知字段返回 400。

### 响应

```json
{
  "total": null,
  "returned": 1,
  "truncated": false,
  "items": [
    {
      "file_path": "src/parser.rs",
      "code_chunk": "fn parse_file(path: &Path) -> Result<ParsedFile> { ... }",
      "start_line": 10,
      "end_line": 25,
      "entity_type": "function",
      "entities": [
        { "stable_id": "sym_...", "name": "parse_file", "score": 0.95 }
      ],
      "score": 0.95,
      "sources": ["vector", "bm25"],
      "contributing_sub_queries": 0,
      "content_state": "full"
    }
  ],
  "elapsed_ms": 150,
  "sources_used": ["vector", "bm25"],
  "relation": { "relation_epoch": 42, "relation_stale": false }
}
```

**响应字段**:

| 字段 | 类型 | 描述 |
|-----|------|------|
| `total` | number? | 过滤前总数；融合与截断前无总数时为 `null` |
| `returned` | number | 本次返回条目数 |
| `truncated` | boolean | 结果是否可能被截断 |
| `items` | SearchResultItem[] | 搜索结果列表 |
| `elapsed_ms` | number | 耗时（毫秒） |
| `sources_used` | string[] | 使用的搜索源 |
| `relation` | SearchRelationStamp? | 查询时关系快照版本；无快照时整组省略 |

**SearchResultItem 字段**:

| 字段 | 类型 | 描述 |
|-----|------|------|
| `file_path` | string | 文件路径 |
| `code_chunk` | string | 代码片段或引用 |
| `start_line` / `end_line` | number | 1-based 起止行号 |
| `entity_type` | string? | 实体类型（function, class 等） |
| `entities` | SearchEntityRef[] | 结构化实体引用，含可选 `stable_id`、`name`、`score` |
| `score` | number | 融合后统一分数 |
| `sources` | string[] | 贡献该结果的召回路径 |
| `contributing_sub_queries` | number | 命中该结果的子查询数（单查询为 0） |
| `content_state` | `ContentStateDto` | `full` 或各类 `reference_*` 引用状态 |
| `expanded` / `expanded_nodes` | boolean / number | 调用图邻居扩展标记与数量 |
| `forward_nodes` / `backward_nodes` | number | 扩展的 callee / caller 数量 |
| `omitted_self_evident` | number | 因正文可直接推断而省略的扩展数 |
| `secondary_evidence` | SecondaryEvidenceDto? | 混合融合中落选路径的代表性引用 |

`SearchEntityRef.stable_id` 为可直接传入关系与图接口的稳定符号 id；无关系快照时省略该字段。响应不再包含数值 entity id，也不再输出流水线阶段计时 `stages`。

### 示例

```bash
# 基本搜索
curl -X POST "http://localhost:9000/api/search" \
  -H "Content-Type: application/json" \
  -d '{"project_id": 1, "query": "parse file"}'

# 向量搜索
curl -X POST "http://localhost:9000/api/search" \
  -H "Content-Type: application/json" \
  -d '{
    "project_id": 1,
    "query": "function to parse file",
    "query_type": "vector",
    "limit": 5
  }'

# 带过滤的搜索
curl -X POST "http://localhost:9000/api/search" \
  -H "Content-Type: application/json" \
  -d '{
    "project_id": 1,
    "query": "error handling",
    "query_type": "hybrid",
    "directory_prefix": "src/",
    "min_score": 0.7
  }'
```

## POST /api/search/files

项目内文件路径模糊搜索，与 MCP `file_search` 共用 `cce-api` DTO。

**请求字段**: `project_id`（必填正整数）、`query`（必填模糊路径文本）、`limit`（默认 10，范围 `1..=100`）、`detail`（默认 `false`，为 `true` 时附带 `size_bytes` 与 `line_count`）、`directory_prefix`、`exclude_content_types`、`include_patterns`、`exclude_patterns`。

**响应**: `total`（为 `null`，后端按 limit 分页且无总数）、`returned`、`truncated`、`items`（`FileSearchItem[]`，含 `path` 及可选的详细字段）。
