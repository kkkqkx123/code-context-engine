# Wiki 域 HTTP 端点
> 操作数：2
| Method | Path | Handler (operationId) | Parameters / Body |
|--------|------|------------------------|-------------------|
| GET | `/api/project/{project_id}/wiki/context` | `handle_wiki_context` | external_deps_mode (p), include_snippets (p), include_mermaid (p), sections (p), module (p), files (p), file_limit (p), file_offset (p), entity_limit (p), entity_offset (p), expected_data_epoch (p), expected_relation_epoch (p), allow_cross_epoch (p), project_id (p) |
| POST | `/api/project/{project_id}/wiki/diff` | `handle_wiki_diff` | project_id (p), body (WikiDiffRequest) |
