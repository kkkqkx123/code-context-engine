# 工具 API

## POST /api/tools/compress

压缩代码文件（AST转自然语言）。

该端点将代码文件解析为AST，然后将实体转换为自然语言描述，用于简化大型单体文件的理解。

### 请求

**方法**: `POST`

**Content-Type**: `application/json`

**请求体**:

```json
{
  "project_id": 1,
  "file_path": "src/main.rs",
  "include_entities": true
}
```

**请求字段**:

| 字段 | 类型 | 必填 | 默认值 | 描述 |
|-----|------|------|--------|------|
| `project_id` | number | **是** | - | 项目 ID，必须为正整数 |
| `file_path` | string | 是 | - | 项目相对文件路径 |
| `include_entities` | boolean | 否 | `false` | 是否在响应中包含类型化实体信息 |

分组是 grouper 的内部中间态，不进入 wire：`include_groups` 参数与 `groups` 字段已删除。

### 响应

```json
{
  "file_path": "src/main.rs",
  "language": "rust",
  "file_hash": "sha256:...",
  "from_cache": false,
  "entities": [
    { "name": "main", "kind": "function", "signature": "fn main()", "start_line": 1, "end_line": 10 }
  ],
  "semantic_text": "The file contains a main function that initializes the application..."
}
```

`entities` 为类型化 `CompressEntityInfo[]`（名称、kind、可选签名、1-based 起止行），不提供时省略。成功响应直接返回业务字段，无顶层 `success`/`data`/`error` 包装。

### 示例

```bash
curl -X POST "http://localhost:9000/api/tools/compress" \
  -H "Content-Type: application/json" \
  -d '{
    "project_id": 1,
    "file_path": "src/main.rs",
    "include_entities": true
  }'
```

---

## POST /api/tools/compress/batch

批量压缩代码文件（AST转自然语言）。

### 请求

**方法**: `POST`

**Content-Type**: `application/json`

**请求体**:

```json
{
  "project_id": 1,
  "file_paths": ["src/main.rs", "src/lib.rs"],
  "include_entities": false,
  "max_concurrency": 4
}
```

**请求字段**:

| 字段 | 类型 | 必填 | 默认值 | 描述 |
|-----|------|------|--------|------|
| `project_id` | number | **是** | - | 项目 ID，必须为正整数 |
| `file_paths` | string[] | 是 | - | 项目相对文件路径列表 |
| `include_entities` | boolean? | 否 | - | 是否包含实体信息 |
| `max_concurrency` | number | 否 | 见服务默认 | 最大并发任务数 |

### 响应

```json
{
  "successes": [
    { "path": "src/main.rs", "result": { "file_path": "src/main.rs", "semantic_text": "..." } }
  ],
  "failures": [
    { "path": "src/lib.rs", "error": { "code": "PARSE_ERROR", "message": "..." } }
  ]
}
```

逐条成败通过 `successes` 与 `failures` 两个数组带内表达，失败条目携带 `ErrorDetail`。

### 示例

```bash
curl -X POST "http://localhost:9000/api/tools/compress/batch" \
  -H "Content-Type: application/json" \
  -d '{
    "project_id": 1,
    "file_paths": ["src/main.rs", "src/lib.rs"]
  }'
```

---

## POST /api/tools/diagnose

诊断代码语法错误（基于AST解析）。

该端点使用tree-sitter解析代码，检测语法错误，如未闭合的括号、未闭合的字符串、缺少分号等。

### 请求

**方法**: `POST`

**Content-Type**: `application/json`

**请求体**:

```json
{
  "code": "fn main() { let x = 1; }",
  "language": "rust",
  "file_name": "main.rs",
  "include_ast": false
}
```

**请求字段**:

| 字段 | 类型 | 必填 | 默认值 | 描述 |
|-----|------|------|--------|------|
| `code` | string | 是 | - | 要诊断的代码内容 |
| `language` | string | 否 | 自动检测 | 编程语言（从file_name或自动检测） |
| `file_name` | string | 否 | - | 文件名（用于语言检测和错误消息） |
| `include_ast` | boolean | 否 | `false` | 是否在响应中包含AST结构 |

**支持的语言**:

Rust, Python, JavaScript, TypeScript, C, C++, C#, Go, Java, Kotlin, Ruby, PHP, JSON, YAML, TOML, XML, HTML, CSS, SCSS, LESS, Vue, Svelte, JSX, TSX

### 响应

返回扁平 `DiagnoseResult`（`language`、`is_valid`、`ast`、`diagnostics`），不含顶层 `success` 与 `result` 包装：

```json
{
  "language": "rust",
  "is_valid": true,
  "ast": null,
  "diagnostics": []
}
```

有语法错误时：

```json
{
  "language": "rust",
  "is_valid": false,
  "ast": null,
  "diagnostics": [
    {
      "kind": "MissingClosingBrace",
      "position": {"row": 4, "column": 0},
      "span": null,
      "message": "Expected '}' to close block",
      "precision": "High"
    }
  ]
}
```

### 示例

```bash
curl -X POST "http://localhost:9000/api/tools/diagnose" \
  -H "Content-Type: application/json" \
  -d '{
    "code": "fn main() { let x = 1; }",
    "language": "rust"
  }'
```

---

## POST /api/tools/fold

无状态文件折叠，抽取符号骨架。纯计算，不读写索引，不要求项目上下文，不要求文件落在服务端磁盘。

语言按显式语言、文件名后缀、未知顺序解析，未知语言、解析失败、超限、空输入一律降级返回截断文本并标记结构未知。

### 请求

**方法**: `POST`

**Content-Type**: `application/json`

**请求体**:

```json
{
  "text": "pub struct User { pub name: String }",
  "language": "rust",
  "file_name": "user.rs",
  "max_tokens": 2000,
  "mode": "detailed"
}
```

**请求字段**:

| 字段 | 类型 | 必填 | 默认值 | 描述 |
|-----|------|------|--------|------|
| `text` | string | 是 | - | 待折叠原始文本 |
| `language` | string | 否 | 自动推断 | 语言提示，优先于文件名 |
| `file_name` | string | 否 | - | 文件名提示，用于后缀推断 |
| `max_tokens` | number | 否 | `2000` | 期望上限，上限 `8000` |
| `mode` | string | 否 | `detailed` | `detailed` 含签名，`minimal` 仅名称 |

当 `max_tokens` 小到无法容纳可表达的结构骨架时，响应仍为成功，但 `structure_known=false`，`folded_text` 为原始文本截断结果。

### 响应

```json
{
  "folded_text": "// Definitions:\n1 | struct User",
  "language": "Rust",
  "structure_known": true,
  "original_tokens": 120,
  "folded_tokens": 18,
  "kept_sections": 1,
  "dropped_sections": 0
}
```

### 示例

```bash
curl -X POST "http://localhost:9000/api/tools/fold" \
  -H "Content-Type: application/json" \
  -d '{
    "text": "fn main() {}",
    "language": "rust",
    "max_tokens": 2000
  }'
```

---

## POST /api/tools/fold/batch

批量无状态文件折叠，语义与单条折叠完全一致。调用方一次发送快照内的多个条目，服务端顺序逐条折叠后一次返回，按请求顺序回填。

每个条目缺省时继承全局默认值，条目显式值优先。`max_concurrency` 为前向兼容保留字段，首版忽略并始终顺序执行。

条目级问题（未知语言、解析失败、结果为空、空输入、单条超限）统一降级为截断结果并标记 `structure_known=false`，不进入失败数组。请求级错误（条目数组为空、条目数超限、请求体总大小超限）返回 `INVALID_REQUEST`，提示调用方拆分发送。

限额：单次最多 `32` 条，条目文本总大小最多 `2000000` 字节。合法请求的响应结果数恒等于请求条目数。

### 请求

**方法**: `POST`

**Content-Type**: `application/json`

**请求体**:

```json
{
  "items": [
    {"id": "msg-1", "text": "pub struct User { pub name: String }", "language": "rust"},
    {"id": "msg-2", "text": "def hello():\n    pass\n", "file_name": "hello.py"}
  ],
  "max_tokens": 2000,
  "mode": "detailed"
}
```

**请求字段**:

| 字段 | 类型 | 必填 | 默认值 | 描述 |
|-----|------|------|--------|------|
| `items` | object[] | 是 | - | 待折叠条目，顺序与结果顺序一致 |
| `items[].id` | string | 是 | - | 调用方稳定标识，原样回显 |
| `items[].text` | string | 是 | - | 待折叠原始文本 |
| `items[].language` | string | 否 | 全局值 | 语言提示，优先于文件名 |
| `items[].file_name` | string | 否 | - | 文件名提示，用于后缀推断 |
| `items[].max_tokens` | number | 否 | 全局值/`2000` | 期望上限，上限 `8000` |
| `items[].mode` | string | 否 | 全局值/`detailed` | `detailed` 含签名，`minimal` 仅名称 |
| `language` | string | 否 | - | 全局语言默认值 |
| `max_tokens` | number | 否 | `2000` | 全局期望上限默认值 |
| `mode` | string | 否 | `detailed` | 全局模式默认值 |
| `max_concurrency` | number | 否 | - | 保留字段，首版忽略 |

### 响应

```json
{
  "results": [
    {
      "id": "msg-1",
      "folded_text": "// Definitions:\n1 | struct User",
      "language": "Rust",
      "structure_known": true,
      "original_tokens": 120,
      "folded_tokens": 18,
      "kept_sections": 1,
      "dropped_sections": 0
    }
  ],
  "stats": {
    "total_original_tokens": 140,
    "total_folded_tokens": 30,
    "structure_known_count": 1
  }
}
```

### 示例

```bash
curl -X POST "http://localhost:9000/api/tools/fold/batch" \
  -H "Content-Type: application/json" \
  -d '{
    "items": [
      {"id": "msg-1", "text": "fn main() {}", "language": "rust"}
    ],
    "max_tokens": 2000
  }'
```

---

## POST /api/search/keyword

BM25 关键词搜索（原 `/api/tools/keyword-search` 已迁入搜索家族）。从 BM25 索引中检索匹配的代码块，并附带文件路径与行号；返回的 `snippet` 为原始源码文本，不含任何标记。

### 请求

**方法**: `POST`

**Content-Type**: `application/json`

**请求体**:

```json
{
  "query": "async fn handle",
  "limit": 10,
  "project_id": 1,
  "offset": 0,
  "term_operator": "or"
}
```

**请求字段**:

| 字段 | 类型 | 必填 | 默认值 | 描述 |
|-----|------|------|--------|------|
| `query` | string | 是 | - | 搜索关键词 |
| `limit` | number | 否 | `10` | 最大返回结果数，范围 `1..=100`（原 `top_n`） |
| `project_id` | number | **是** | - | 项目 ID，必须为正整数 |
| `epoch` | number? | 否 | - | 版本感知过滤的可选 epoch |
| `offset` | number | 否 | `0` | 分页偏移 |
| `term_operator` | `KeywordTermOperator` | 否 | `"or"` | 多词组合枚举：`or` / `and` |

### 响应

```json
{
  "query": "async fn handle",
  "total": null,
  "returned": 1,
  "truncated": false,
  "results": [
    {
      "chunk_id": "abc123",
      "score": 0.85,
      "file_path": "src/server.rs",
      "title": "handle_request",
      "snippet": "pub async fn handle(req: Request) -> Response { ... }",
      "start_line": 10,
      "end_line": 25
    }
  ]
}
```

BM25 后端按 offset/limit 分页且不提供总数，因此 `total` 为 `null`。

### 示例

```bash
curl -X POST "http://localhost:9000/api/search/keyword" \
  -H "Content-Type: application/json" \
  -d '{
    "query": "async fn handle",
    "limit": 10,
    "project_id": 1
  }'
```

---

## POST /api/tools/symbols

获取文件中的符号信息。响应平铺 `relation_epoch`（快照过期时附 `relation_info`），逐文件结果含条目级 `success` 与 `symbols`。

### 请求

**方法**: `POST`

**Content-Type**: `application/json`

**请求体**:

```json
{
  "project_id": 1,
  "paths": ["src/main.rs", "src/lib.rs"]
}
```

**请求字段**:

| 字段 | 类型 | 必填 | 默认值 | 描述 |
|-----|------|------|--------|------|
| `project_id` | number | **是** | - | 项目 ID，必须为正整数 |
| `paths` | string[] | 是 | - | 项目相对文件路径列表 |

### 响应

```json
{
  "results": [
    {
      "path": "src/main.rs",
      "success": true,
      "symbol_count": 1,
      "symbols": [
        {
          "name": "main",
          "kind": "function",
          "line": 1,
          "end_line": 10,
          "detail": "fn main()"
        }
      ]
    }
  ],
  "success_count": 1,
  "fail_count": 0,
  "relation_epoch": 42
}
```

### 示例

```bash
curl -X POST "http://localhost:9000/api/tools/symbols" \
  -H "Content-Type: application/json" \
  -d '{"project_id": 1, "paths": ["src/main.rs"]}'
```

---

## POST /api/tools/references

查找符号的所有引用。响应平铺 `RelationMeta`，每条引用附可选 `callee_stable_id`，调用者实体信息含 `stable_id`，可直接衔接实体与图接口。

### 请求

**方法**: `POST`

**Content-Type**: `application/json`

**请求体**:

```json
{
  "project_id": 1,
  "path": "src/main.rs",
  "line": 10,
  "column": 5,
  "symbol": "parse_file",
  "include_snippet": true,
  "include_entity_info": false
}
```

**请求字段**:

| 字段 | 类型 | 必填 | 默认值 | 描述 |
|-----|------|------|--------|------|
| `project_id` | number | **是** | - | 项目 ID，必须为正整数 |
| `path` | string | 是 | - | 包含符号的项目相对文件路径 |
| `line` | number | 是 | - | 1-based 行号 |
| `column` | number | 否 | - | 1-based 列号 |
| `symbol` | string? | 否 | - | 符号名称（可选，用于文档） |
| `context_lines` | number? | 否 | - | 包含的上下文行数 |
| `include_snippet` | boolean? | 否 | - | 是否为每个引用包含代码片段 |
| `include_entity_info` | boolean? | 否 | - | 是否包含调用者实体信息 |

### 响应

```json
{
  "symbol": "parse_file",
  "total_count": 2,
  "file_count": 2,
  "references": [
    {
      "path": "src/main.rs",
      "count": 1,
      "references": [
        {
          "path": "src/main.rs",
          "line": 10,
          "column": 5,
          "end_line": 10,
          "end_column": 18,
          "snippet": "fn parse_file() { ... }",
          "callee_stable_id": "sym_...",
          "caller_entity": { "name": "main", "kind": "function", "stable_id": "sym_..." }
        }
      ]
    }
  ],
  "relation_epoch": 42
}
```

### 示例

```bash
curl -X POST "http://localhost:9000/api/tools/references" \
  -H "Content-Type: application/json" \
  -d '{"project_id": 1, "path": "src/main.rs", "line": 10, "column": 5}'
```

---

## POST /api/tools/definition

跳转到符号定义。结果中的 `location.stable_id` 为稳定符号 id，可直接传入实体与图接口。

### 请求

**方法**: `POST`

**Content-Type**: `application/json`

**请求体**:

```json
{
  "project_id": 1,
  "path": "src/indexer.rs",
  "line": 45,
  "column": 10,
  "symbol": "parse_file",
  "include_body": false
}
```

**请求字段**:

| 字段 | 类型 | 必填 | 默认值 | 描述 |
|-----|------|------|--------|------|
| `project_id` | number | **是** | - | 项目 ID，必须为正整数 |
| `path` | string | 是 | - | 项目相对文件路径 |
| `line` | number | 是 | - | 1-based 行号 |
| `column` | number | 否 | - | 1-based 列号 |
| `symbol` | string? | 否 | - | 符号名称（可选，用于文档） |
| `include_body` | boolean | 否 | `false` | 是否包含完整的定义体 |

### 响应

```json
{
  "symbol": "parse_file",
  "definitions": [
    {
      "location": {
        "path": "src/parser.rs",
        "stable_id": "sym_...",
        "line": 10,
        "end_line": 25
      },
      "name": "parse_file",
      "kind": "function",
      "code": "fn parse_file() { ... }",
      "signature": "fn parse_file() -> Result<ParsedFile>"
    }
  ],
  "relation_epoch": 42
}
```

### 示例

```bash
curl -X POST "http://localhost:9000/api/tools/definition" \
  -H "Content-Type: application/json" \
  -d '{"project_id": 1, "path": "src/indexer.rs", "line": 45, "column": 10}'
```

---

## GET /api/project/{project_id}/file/content

项目文件的有界、行号化读取，与 MCP `read_file` 共用 `ReadFileResponse` DTO。

**Query 参数**: `path`（项目相对文件路径，必填）、`start_line`（1-based 起始行，默认 1）、`limit`（最大行数，默认 200，范围 `1..=2000`）。

**响应**: `path`、`start_line`、`end_line`（均 1-based）、`total_lines`、`lines`（按行序排列的字符串数组）、`truncated`（是否触达行数上限）。

```bash
curl "http://localhost:9000/api/project/1/file/content?path=src/main.rs&start_line=1&limit=50"
```

## GET /api/project/{project_id}/file/outline

单文件符号大纲，与 MCP `file_outline` 共用 `FileOutlineResponse` DTO。

**Query 参数**: `path`（项目相对文件路径，必填）。

**响应**: `path`、`total_lines`、`symbols`（`SymbolInfo[]`）。

```bash
curl "http://localhost:9000/api/project/1/file/outline?path=src/main.rs"
```
