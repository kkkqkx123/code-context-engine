# Health 域 HTTP 端点
> 操作数：4
| Method | Path | Handler (operationId) | Parameters / Body |
|--------|------|------------------------|-------------------|
| GET | `/api/health` | `handle_health` |  |
| GET | `/api/health/bm25` | `handle_bm25_health` |  |
| GET | `/api/health/embedding` | `handle_embedding_health` |  |
| GET | `/api/health/qdrant` | `handle_qdrant_health` |  |
