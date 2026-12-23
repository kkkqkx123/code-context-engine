# Logs 域 HTTP 端点
> 操作数：7
| Method | Path | Handler (operationId) | Parameters / Body |
|--------|------|------------------------|-------------------|
| GET | `/api/logs` | `handle_get_logs` | level (q), module (q), query (q), start_time (q), end_time (q), page (q), page_size (q) |
| GET | `/api/logs/config` | `handle_get_log_config` |  |
| PUT | `/api/logs/config` | `handle_update_log_config` | body (UpdateLogConfigRequest) |
| GET | `/api/logs/files` | `handle_list_log_files` |  |
| DELETE | `/api/logs/files/{name}` | `handle_delete_log_file` | name (p) |
| GET | `/api/logs/files/{name}/download` | `handle_download_log_file` | name (p) |
| POST | `/api/logs/rotate` | `handle_rotate_logs` |  |
