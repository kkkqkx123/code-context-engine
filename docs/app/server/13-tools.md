# Tools 域 HTTP 端点
> 操作数：12
| Method | Path | Handler (operationId) | Parameters / Body |
|--------|------|------------------------|-------------------|
| GET | `/api/project/{project_id}/file/content` | `handle_read_file` | path (q), start_line (q), limit (q), project_id (p) |
| GET | `/api/project/{project_id}/file/outline` | `handle_file_outline` | path (q), project_id (p) |
| POST | `/api/tools/compress` | `handle_compress` | body (CompressRequest) |
| POST | `/api/tools/compress/batch` | `handle_compress_batch` | body (BatchCompressRequest) |
| POST | `/api/tools/definition` | `handle_goto_definition` | body (GotoDefinitionRequest) |
| POST | `/api/tools/diagnose` | `handle_diagnose` | body (DiagnoseRequest) |
| POST | `/api/tools/fold` | `handle_fold` | body (FoldRequest) |
| POST | `/api/tools/fold/batch` | `handle_fold_batch` | body (BatchFoldRequest) |
| POST | `/api/tools/parse` | `handle_parse` | body (ParseRequest) |
| POST | `/api/tools/references` | `handle_find_references` | body (FindReferencesRequest) |
| POST | `/api/tools/summary` | `handle_summary` | body (SummaryRequest) |
| POST | `/api/tools/symbols` | `handle_get_symbols` | body (GetSymbolsRequest) |
