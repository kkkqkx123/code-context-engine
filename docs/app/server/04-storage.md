# Storage 域 HTTP 端点
> 操作数：6
| Method | Path | Handler (operationId) | Parameters / Body |
|--------|------|------------------------|-------------------|
| DELETE | `/api/project/{project_id}/index` | `handle_clear_index` | project_id (p), body (ClearIndexRequest) |
| DELETE | `/api/project/{project_id}/index/batch` | `handle_batch_delete` | project_id (p), body (BatchDeleteRequest) |
| DELETE | `/api/project/{project_id}/index/entity/{id}` | `handle_delete_entity` | project_id (p), id (p) |
| DELETE | `/api/project/{project_id}/index/file/{path}` | `handle_delete_file` | project_id (p), path (p) |
| GET | `/api/project/{project_id}/index/stats` | `handle_index_stats` | project_id (p) |
| GET | `/api/storage/status` | `handle_storage_status` |  |
