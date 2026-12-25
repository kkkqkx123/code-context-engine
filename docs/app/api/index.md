# 索引操作 API

全局索引端点已收编到项目作用域：`POST /api/index` 已删除。调用方先创建或选定项目，再触发 `POST /api/project/{project_id}/index`（详见 [project.md](./project.md)），响应统一为 `IndexResponse`。项目索引触发、清空、删除与统计均使用 `/api/project/{project_id}/index` 前缀，详见 [storage.md](./storage.md)。

## POST /api/project/{project_id}/index/incremental

对已有项目执行增量索引。

### 请求

**方法**: `POST`

**Content-Type**: `application/json`

**请求体**:

```json
{
  "files_to_index": ["src/new_file.rs", "src/modified_file.rs"],
  "files_to_remove": ["src/deleted_file.rs"],
  "force_reindex": false
}
```

项目 ID 通过路径传入，请求体不再接受 `project_id` 或 `project_path`。

**请求字段**:

| 字段 | 类型 | 必填 | 默认值 | 描述 |
|-----|------|------|--------|------|
| `files_to_index` | string[] | 否 | `[]` | 要索引的项目相对文件路径（新增或修改） |
| `files_to_remove` | string[] | 否 | `[]` | 要移除的项目相对文件路径 |
| `force_reindex` | boolean | 否 | `false` | 是否强制重建 |

### 响应

```json
{
  "files_indexed": 2,
  "files_removed": 1,
  "total_entities": 50,
  "total_vectors": 50,
  "elapsed_ms": 500,
  "errors": []
}
```

| 字段 | 类型 | 描述 |
|-----|------|------|
| `files_indexed` | number | 索引的文件数 |
| `files_removed` | number | 删除的文件数 |
| `total_entities` | number | 提取的实体总数 |
| `total_vectors` | number | 存储的向量总数 |
| `elapsed_ms` | number | 耗时（毫秒） |
| `errors` | string[] | 错误列表 |

### 示例

```bash
curl -X POST "http://localhost:9000/api/project/1/index/incremental" \
  -H "Content-Type: application/json" \
  -d '{
    "files_to_index": ["src/new_file.rs"],
    "files_to_remove": ["src/old_file.rs"]
  }'
```

---

## POST /api/tools/parse

解析单个文件并返回解析结果（无状态，不存储）。原 `/api/parse` 已迁移至工具家族。响应中的数值 `ordinal` 与 `caller_ordinal`/`callee_ordinal` 仅表示解析结果内的本地序号，不是跨端点实体标识。

### 请求

**方法**: `POST`

**Content-Type**: `application/json`

**请求体**:

```json
{
  "file_path": "src/main.rs"
}
```

**请求字段**:

| 字段 | 类型 | 必填 | 默认值 | 描述 |
|-----|------|------|--------|------|
| `file_path` | string | 是 | - | 要解析的文件路径 |

### 响应

```json
{
  "file_path": "src/main.rs",
  "language": "rust",
  "encoding": "utf-8",
  "entities": [
    {
      "ordinal": 1,
      "kind": "function",
      "name": "main",
      "signature": "fn main()",
      "start_line": 1,
      "end_line": 10,
      "doc_comment": "Main entry point"
    }
  ],
  "relations": [
    {
      "caller_ordinal": 1,
      "callee_ordinal": 2,
      "relation_type": "calls",
      "line": 5
    }
  ],
  "elapsed_ms": 50
}
```

**EntityInfo 字段**: `ordinal`（本地序号）、`kind`、`name`、`signature?`、`start_line`、`end_line`、`doc_comment?`。

**RelationInfo 字段**: `caller_ordinal`、`callee_ordinal`、`relation_type`、`line`。

### 示例

```bash
curl -X POST "http://localhost:9000/api/tools/parse" \
  -H "Content-Type: application/json" \
  -d '{"file_path": "src/main.rs"}'
```
