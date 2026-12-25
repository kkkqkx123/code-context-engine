# Retry Queue 域 HTTP 端点
> 操作数：5
| Method | Path | Handler (operationId) | Parameters / Body |
|--------|------|------------------------|-------------------|
| DELETE | `/api/retry-queue` | `handle_retry_queue_clear` | project_id (q) |
| GET | `/api/retry-queue` | `handle_retry_queue_status` | project_id (q) |
| DELETE | `/api/retry-queue/dead` | `handle_retry_queue_dead_clear` | project_id (q) |
| GET | `/api/retry-queue/dead` | `handle_retry_queue_dead_list` | project_id (q) |
| POST | `/api/retry-queue/process` | `handle_retry_queue_process` | project_id (q) |
