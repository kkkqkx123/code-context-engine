# CCE MCP Reference

Launch: `cce-cli mcp stdio` (local MCP clients) or `cce-cli mcp http` (streamable HTTP). Both accept `--config <file>` (forwarded as `CCE_CONFIG`) and `--binary <path>`.

## Tool profiles

- `full` — every tool below (default for the full profile).
- `read_only` — only the 17 Read tools; `index_project` and `incremental_index` are excluded. An explicit allow-list intersects with the profile; the stricter side always wins, so a write tool can never be widened in.

## Budgets (read-only tools only, server-enforced, config defaults)

| Limit | Default |
|---|---|
| Tool calls per run | 200 |
| Tool calls per page of a run | 20 |
| Returned items per read query | 500 |
| Lines per `read_file` call | 2000 |

Deterministic tools (`read_file`, `file_outline`, `entity_detail`, `graph_module`, `graph_ego`, `keyword_search`, `file_search`) reuse cached results within one run and snapshot epoch without consuming budget (cache TTL 900 s). Budget exhaustion returns a structured refusal with a fallback hint; degrade to package-only answers instead of retrying.

Runs carry metadata so the server can track budgets across calls: `run_id`, `page_id`, `snapshot_epoch` (sent as call `_meta.wiki_run` when operating under a wiki generation run).

## Read tools

### search
Hybrid/semantic/keyword code search. Input: `project_id` (i64, required), `query` (string, required), `limit` (1–100, default 10), `query_type` (`vector`|`bm25`|`hybrid`, default hybrid), `min_score`, `directory_prefix` (e.g. `"src/parser"`), `exclude_patterns`/`include_patterns` (glob arrays), `exclude_content_types` (array from `test`/`generated`/`dependency`/`vendor`), `include_categories`/`exclude_categories` (array from `code`/`config`/`documentation`/`schema`/`other`), `enable_rerank`, `rerank_max_candidates`, `query_intent` (`semantic`|`keyword`|`hybrid`|`entity`), `expand` (resolve call-graph neighbours of top hits).

Output: `total`, `elapsed_ms`, `sources`, `relation_epoch`, `relation_stale`, `items[]` (each with `file_path`, `start_line`, `end_line`, `code_chunk`, `entity_type`).

```json
{"project_id": 1, "query": "checkout retry logic", "query_type": "hybrid", "limit": 10}
```

### aggregated_search
Multi-intent search merged against one snapshot with per-intent accounting. Input: `project_id` (required), `query` (original question; used as rerank context), `sub_queries` (1–16 entries of `{text, query_type?, weight?}`, weight in (0,1]), plus the same filter fields as `search`. Prefer one `aggregated_search` call over N independent `search` calls: duplicate bodies collapse and per-intent stats show which intent paid off.

```json
{"project_id": 1, "query": "how does refund flow work",
 "sub_queries": [
   {"text": "refund", "query_type": "bm25", "weight": 0.8},
   {"text": "money back after payment failure", "query_type": "vector"}
 ]}
```

### file_search
Fuzzy file-path search. Input: `project_id` (required), `query` (required), `limit` (default 10), `detail` (attach size/line counts), `directory_prefix`, `exclude_patterns`, `include_patterns`, `exclude_content_types`.

### keyword_search
BM25 keyword search with raw source snippets. Input: `project_id` (required), `query` (required), `top_n` (1–100, default 10), `offset`, `term_operator` (`or`|`and`, default `or`).

### entity_detail
Resolve one stable symbol ID to its definition. Input: `project_id` (required), `entity_id` (required, e.g. `sym_…`). Output: `entity{stable_id, name, file_path}`, `signature`, `start_line`, `end_line`, `doc_comment`, `relation_epoch`.

### entity_callees / entity_callers
One hop of call edges. Input: `project_id` (required), `entity_id` (required), `offset`, `limit` (default 20). Output items carry `caller`, `callee_id`/`callee_name`, `relation_type`, `is_external`, `start_line`.

### call_chain
Directed traversal. Input: `project_id` (required), `entity_id` (required), `direction` (`forward`/`down`/`callees` for callees — default; `backward`/`up`/`callers` for callers), `max_depth` (default 3, 0 = unlimited), `offset`, `limit`.

### list_projects
No input. Output: `projects[]` with id, name, root_path.

### get_project
Input: `project_id`. Output: `id`, `name`, `root_path`, `version`.

### read_file
Bounded line-numbered source window. Input: `project_id` (required), `path` (project-relative, required), `offset` (1-based first line, default 1), `limit` (default 200, hard cap 2000). Output: `path`, `start_line`, `end_line`, `total_lines`, `lines[]`, `truncated`.

```json
{"project_id": 1, "path": "src/services/order.rs", "offset": 40, "limit": 120}
```

### file_outline
Symbol skeleton of one file. Input: `project_id` (required), `path` (required).

### fold
Stateless fold of raw text into a skeleton — no project context; unknown languages degrade to truncated text with `structure_known=false`. Input: `text` (required), `language`, `file_name` (suffix inference), `max_tokens`, `mode` (`detailed`|`minimal`). Output: `folded_text`, `language`, `structure_known`, `original_tokens`, `folded_tokens`, `kept_sections`, `dropped_sections`.

### fold_batch
Batch fold. Input: `items[]` (each `{id, text, language?, file_name?, max_tokens?, mode?}`), global `language`, `max_tokens`, `mode`. Results are paired by the caller-provided `id`.

### graph_module
Module relations of one file. Input: `project_id` (required), `file` (project-relative path, required). Output: `exports`, `caller_files`, `imports[]` (`entity_id`, `target`, `relation`, `domain`), `relation_epoch`.

### graph_ego
Bounded neighborhood of one entity. Input: `project_id` (required), `entity_id` (required), `depth` (default 1), `direction` (`out`|`forward`|`in`|`backward`|`both`, default `both`), `offset`, `limit` (default 500), `domains` (comma-separated string), `relation_types` (comma-separated string), `include_external` (default true). Output: `nodes[]`, `edges[]`, `total_nodes`, `total_edges`, `truncated`, `relation_epoch`.

### health
Engine health. Input: `project_id` (required). Output: `metadata_store_configured`, `bm25_enabled`, `relation{relation_epoch, relation_rebuilding, rebuild_required, stale, ...}`.

## Write tools (full profile only)

### index_project
Full index pass. Input: `project_id` (required), `root_dir` (defaults to the registered root path), `extensions` (array; empty = project config), `exclude_dirs` (array; empty = project config).

### incremental_index
Delta re-index of explicit file changes. Input: `project_id` (required), `files` (array of project-relative paths, 1+ required), `deleted` (empty, one boolean for all, or one boolean per file — aligned with `files`).

```json
{"project_id": 1, "files": ["src/order.rs", "src/legacy.rs"], "deleted": [false, true]}
```

## Surface coverage differences

These capabilities exist **only in the CLI** (see [cli.md](cli.md)): call paths (`entity call-path`), inheritance/implementations, `graph path`/`subgraph`/`components`/`communities`/`export`, impact queries, cycles, `graph structural`, all contract queries, `wiki context`/`wiki diff`, dead-letter management, and gateway operations. Switch to the CLI when a task needs them.
