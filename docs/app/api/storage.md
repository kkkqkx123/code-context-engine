# 存储管理 API

项目索引的清空、删除与统计已全部收编至 `/api/project/{project_id}/index` 前缀；`GET /api/storage/status` 保持全局端点，因为它报告实例级后端组件状态。所有请求体启用 `deny_unknown_fields`，成功响应不含顶层 `success`。

## DELETE /api/project/{project_id}/index

清空指定项目的索引数据。操作幂等，逐后端返回结果以便观测部分失败。

### 请求

**方法**: `DELETE`

**Content-Type**: `application/json`

**请求体**（`ClearIndexRequest`，各布尔开关默认 `false`，请求体本身在此端点保留用于兼容调用方显式指定开关，实际按项目作用域清理项目全部后端）:

```json
{}
```

### 响应

```json
{
  "project_id": 1,
  "backends": [
    { "backend": "vector", "ok": true, "detail": "cleared" },
    { "backend": "bm25", "ok": true, "detail": "cleared" },
    { "backend": "relations", "ok": true, "detail": "cleared" },
    { "backend": "cache", "ok": true, "detail": "cleared" }
  ],
  "elapsed_ms": 500,
  "message": "Index cleared successfully"
}
```

| 字段 | 类型 | 描述 |
| --- | --- | --- |
| `project_id` | number | 项目 ID |
| `backends` | BackendResultInfo[] | 逐后端结果（`backend`、`ok`、`detail`） |
| `elapsed_ms` | number | 耗时（毫秒） |
| `message` | string | 结果描述消息 |

部分后端清空失败时返回 503 错误信封，`error.details` 携带 `project_id` 与 `backends` 明细。

### 示例

```bash
curl -X DELETE "http://localhost:9000/api/project/1/index"
```

---

## DELETE /api/project/{project_id}/index/file/{path}

删除指定文件的项目索引数据。

### 请求

**方法**: `DELETE`

**路径参数**: `project_id`（整数项目 ID）、`path`（项目相对文件路径，URL 编码）

### 响应

```json
{
  "message": "File deleted successfully: src/old_file.rs",
  "file_path": "src/old_file.rs",
  "vectors_deleted": 25,
  "bm25_documents_deleted": 25,
  "relations_deleted": 25,
  "elapsed_ms": 50
}
```

### 示例

```bash
curl -X DELETE "http://localhost:9000/api/project/1/index/file/src%2Fold_file.rs"
```

---

## DELETE /api/project/{project_id}/index/entity/{id}

删除指定实体的索引数据。数值实体 ID 仅允许出现在存储管理语义的删除接口中，不进入查询响应。

### 请求

**方法**: `DELETE`

**路径参数**: `project_id`、`id`（数值实体 ID）

### 响应

```json
{
  "message": "Entity deleted successfully: 123",
  "entity_id": 123,
  "vectors_deleted": 5,
  "bm25_documents_deleted": 5,
  "relations_deleted": 3,
  "elapsed_ms": 30
}
```

### 示例

```bash
curl -X DELETE "http://localhost:9000/api/project/1/index/entity/123"
```

---

## DELETE /api/project/{project_id}/index/batch

批量删除文件和实体。

### 请求

**方法**: `DELETE`

**Content-Type**: `application/json`

**请求体**（不带项目字段）:

```json
{
  "file_paths": ["src/old_file1.rs", "src/old_file2.rs"],
  "entity_ids": [123, 124, 125]
}
```

| 字段 | 类型 | 必填 | 默认值 | 描述 |
| --- | --- | --- | --- | --- |
| `file_paths` | string[] | 否 | `[]` | 要删除的文件路径列表 |
| `entity_ids` | number[] | 否 | `[]` | 要删除的实体 ID 列表 |

### 响应

```json
{
  "files_deleted": 2,
  "entities_deleted": 3,
  "errors": [],
  "elapsed_ms": 100
}
```

### 示例

```bash
curl -X DELETE "http://localhost:9000/api/project/1/index/batch" \
  -H "Content-Type: application/json" \
  -d '{"file_paths": ["src/old_file.rs"], "entity_ids": [123, 124]}'
```

---

## GET /api/project/{project_id}/index/stats

获取项目索引统计信息。

### 请求

**方法**: `GET`

### 响应

```json
{
  "statistics": {
    "total_entities": 5000,
    "total_relations": 1000,
    "total_vectors": 5000,
    "total_bm25_documents": 4500,
    "total_files": 200
  },
  "elapsed_ms": 5
}
```

### 示例

```bash
curl "http://localhost:9000/api/project/1/index/stats"
```

---

## GET /api/storage/status

获取实例级存储后端组件状态（全局端点）。

### 请求

**方法**: `GET`

### 响应

```json
{
  "status": {
    "vector_storage": {
      "backend": "local",
      "connected": true,
      "item_count": 5000,
      "disk_usage_mb": 150.5,
      "version": "0.2.2",
      "last_error": null
    },
    "bm25_storage": {
      "backend": "local",
      "connected": true,
      "item_count": 5000,
      "disk_usage_mb": 50.2,
      "version": null,
      "last_error": null
    },
    "relation_storage": {
      "backend": "local",
      "connected": true,
      "item_count": 1000,
      "disk_usage_mb": 10.3,
      "version": null,
      "last_error": null
    },
    "total_disk_usage_mb": 216.1,
    "process_status": {
      "managed": false,
      "status": "external",
      "running": false
    }
  }
}
```

**StorageComponentStatus 字段**: `backend`（`local`/`qdrant`/`remote`/`unconfigured`）、`connected`、`item_count`、`disk_usage_mb`、`version?`、`last_error?`。

### 示例

```bash
curl "http://localhost:9000/api/storage/status"
```
