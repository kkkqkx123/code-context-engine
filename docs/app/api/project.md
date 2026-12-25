# 项目管理 API

所有项目作用域端点使用整数路径参数 `{project_id}`；成功响应不包裹顶层 `success`，失败统一使用 `ErrorResponse` 信封。项目标识线协议统一为 `project_id: i64`，`ProjectConfig.project_id` 为数值。

## POST /api/project

创建新项目，请求体为 `CreateProjectRequest`，响应为 `ProjectDetailResponse`。

| 字段 | 类型 | 必填 | 默认值 | 描述 |
| --- | --- | --- | --- | --- |
| `name` | string? | 否 | 自动生成 | 项目名称 |
| `root_path` | string | 是 | - | 项目根目录路径 |
| `extensions` | string[] | 否 | `[]` | 要包含的文件扩展名 |
| `exclude_dirs` | string[] | 否 | `[]` | 要排除的目录 |
| `respect_gitignore` | boolean | 否 | `true` | 是否遵守 .gitignore |
| `ignore_patterns` | string[] | 否 | `[]` | 额外的忽略模式 |
| `supply_mode` | string? | 否 | - | 供应模式（`local` / `gateway`） |

```json
{
  "project": {
    "project_id": 1,
    "name": "My Project",
    "root_path": "/path/to/project",
    "extensions": ["rs", "py", "js"],
    "exclude_dirs": ["target", "node_modules"],
    "respect_gitignore": true,
    "ignore_patterns": ["*.test.*"],
    "created_at": "2024-01-15T10:30:00Z",
    "last_indexed": null
  }
}
```

`ProjectConfig` 字段：`project_id`（number）、`name`、`root_path`、`extensions`、`exclude_dirs`、`respect_gitignore`、`ignore_patterns`、`created_at`、`last_indexed`（可空）。

```bash
curl -X POST "http://localhost:9000/api/project" \
  -H "Content-Type: application/json" \
  -d '{
    "name": "My Project",
    "root_path": "/path/to/project",
    "extensions": ["rs", "py"]
  }'
```

---

## GET /api/project

列出所有项目，返回 `ProjectListResponse`（`projects`、`total`）。

```bash
curl "http://localhost:9000/api/project"
```

---

## GET /api/project/{project_id}

获取项目详情，返回 `ProjectDetailResponse`。

```bash
curl "http://localhost:9000/api/project/1"
```

---

## PUT /api/project/{project_id}

更新项目配置，请求体为 `UpdateProjectRequest`（字段均可省略：`name`、`extensions`、`exclude_dirs`、`respect_gitignore`、`ignore_patterns`、`supply_mode`），响应为 `ProjectDetailResponse`。

```bash
curl -X PUT "http://localhost:9000/api/project/1" \
  -H "Content-Type: application/json" \
  -d '{
    "name": "Updated Project Name",
    "extensions": ["rs", "py", "js"]
  }'
```

---

## DELETE /api/project/{project_id}

删除项目，返回 `ProjectDeleteResponse`（`project_id`、`message`）。

```bash
curl -X DELETE "http://localhost:9000/api/project/1"
```

---

## POST /api/project/{project_id}/index

对项目执行全量索引，返回 `IndexResponse`（`project_id`、`files_scanned`、`files_indexed`、`failed_files`、`total_entities`、`total_relations`、`total_vectors`、`elapsed_ms`、`message` 及可选的 `errors`、`degraded_files`、`skipped_permanent`、`circuit_open`）。全局 `POST /api/index` 已删除，响应格式与 [index.md](./index.md) 中的 `IndexResponse` 一致。

| 查询参数 | 类型 | 默认值 | 描述 |
| --- | --- | --- | --- |
| `force_reindex` | boolean | `false` | 是否强制重新索引 |

```bash
# 索引项目
curl -X POST "http://localhost:9000/api/project/1/index"

# 强制重新索引
curl -X POST "http://localhost:9000/api/project/1/index?force_reindex=true"
```
