# Search 域 HTTP 端点
> 操作数：5
| Method | Path | Handler (operationId) | Parameters / Body |
|--------|------|------------------------|-------------------|
| POST | `/api/search` | `handle_search` | body (SearchRequest) |
| POST | `/api/search/aggregated` | `handle_aggregated_search` | body (AggregatedSearchRequest) |
| POST | `/api/search/entities` | `handle_entity_search` | body (EntitySearchRequest) |
| POST | `/api/search/files` | `handle_file_search` | body (FileSearchRequest) |
| POST | `/api/search/keyword` | `handle_keyword_search` | body (KeywordSearchRequest) |
