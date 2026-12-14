# CCE CLI Reference

Binary: `cce-cli`. Global flags `-s/--server`, `-f/--format table|json|plain`, `-v/--verbose`, `-P/--project-id` apply to every command (see SKILL.md). Add `--format json` whenever output is parsed by a script or agent.

## Lifecycle

| Command | Purpose |
|---|---|
| `server run [--config <file>] [--binary <path>]` | Run engine in foreground |
| `server start [--config] [--binary] [--pid-file] [--log-file] [--wait-timeout-secs 30]` | Start in background, wait for health |
| `server stop [--pid-file] [--grace-secs 10]` | Stop background server |
| `server restart [--config] [--binary] [--pid-file] [--log-file] [--wait-timeout-secs 30] [--grace-secs 10]` | Stop then start |
| `server status [--pid-file]` | Local process state + remote health |
| `server logs [--log-file] [--tail 200] [-f/--follow]` | Show/follow background log |
| `mcp stdio [--config <file>] [--binary <path>]` | Serve MCP over stdio |
| `mcp http [--config <file>] [--binary <path>]` | Serve MCP over streamable HTTP |
| `status` | Server status and health check |
| `qdrant process status\|start\|stop\|restart` | Manage external Qdrant process |

`--config` is forwarded as env `CCE_CONFIG`.

## Projects

| Command | Flags |
|---|---|
| `project create` | `--path <dir>` (required), `--name <str>`, `--extensions rs,py,js,ts` (default), `--exclude node_modules,target,.git` (default) |
| `project list` | — |
| `project get <id>` | positional id |
| `project update <id>` | `--name <str>` |
| `project delete <id>` | positional id |
| `project index <id>` | trigger indexing for the registered project |
| `project reload <id>` | hot-reload project configuration |
| `project config <id>` | update project configuration |

```bash
cce-cli project create --path /repos/order-service --name order-service
cce-cli project list --format json
cce-cli project get 1
```

## Indexing

| Command | Flags |
|---|---|
| `index run` | `-P/--project-id <i64>` (required), `--path <dir>` (required), `--extensions rs,py,js,ts,c,cpp,java` (default), `-x/--exclude node_modules,target,.git,vendor` (default), `--ignore-patterns <globs>`, `--gitignore true` (default), `--custom-gitignore <file>`, `--push` (stage via ingest for remote servers), `--no-commit` (push mode), `--token <str>` (env `CCE_API_TOKEN`, push mode), `--timeout-secs <u64>` (single-request path), `--compress <bool>` (push mode) |
| `index incremental` | `-P <i64>` (required), `--add <files,comma>`, `--remove <files,comma>`, `--force` |
| `index parse` | `--file <path>` — parse one file, no storage |
| `index dead-letters` | `-P <i64>` |
| `index retry-dead-letter` | `-P <i64>`, `--files <comma>` (empty = all) |
| `index acknowledge-dead-letter` | `-P <i64>`, `--file <path>` (required), `--module <str>` |

```bash
cce-cli index run -P 1 --path /repos/order-service -x node_modules,target,dist
cce-cli index incremental -P 1 --add src/order.rs,src/line_item.rs
cce-cli index incremental -P 1 --remove src/legacy.rs --force
```

## Search

| Command | Flags |
|---|---|
| `search query` | `-P <i64>` (required), `--query/-q <text>` (required), `--project-path <dir>` (alternative to -P), `-t/--query-type vector\|bm25\|hybrid` (default hybrid), `--limit/-l 10`, `--min-score <f32>`, `--directory <prefix>`, `--exclude-content-types test,generated,vendor`, `--exclude <patterns>`, `--include <patterns>`, `--include-categories code,config,documentation,schema,other`, `--exclude-categories <list>`, `--enable-rerank <bool>`, `--rerank-max-candidates <n>`, `--query-intent semantic\|keyword\|hybrid\|entity`, `--expand <bool>` (call-graph neighbours of top hits) |
| `agg-search` | `-P <i64>`, `--project-path`, repeatable `--bm25 <text[@weight]>`, `--vector <text[@weight]>`, `--hybrid <text[@weight]>` (at least one required; `@weight` in (0,1]), `--bm25-weight 1.0`, `--vector-weight 1.0`, `--hybrid-weight 1.0`, `--limit/-l 10`, plus the same filter/rerank flags as `search query` (`--exclude-patterns`, `--include-patterns`, …) |

```bash
cce-cli search query -P 1 --query "checkout retry logic" -t hybrid -l 10 --format json
cce-cli search query -P 1 --query "OrderService" -t bm25 --directory src/services
# multi-intent: exact symbol + semantic description in one merged snapshot
cce-cli agg-search -P 1 --bm25 "refund@0.8" --vector "money back flow after payment failure" -l 10
```

## Entities

Positional `<id>` accepts a stable ID (`sym_…`), `file#name`, or a bare symbol name.

| Command | Flags |
|---|---|
| `entity function <id>` | `--project-id <i64>` — definition detail |
| `entity calls <id>` | `--project-id`, `--max-depth 3`, `--offset`, `--limit 20`, `--exclude-tests <bool>`, `--directory-prefix <str>`, `--excluded-files <comma>`, `--domains <comma>` (call,dependency,structural,reference,template,other), `--include-external <bool>` |
| `entity callers <id>` | same flags as `calls` |
| `entity call-chain <id>` | same flags plus `--direction/-d up\|down` (default down) |
| `entity call-path` | `--from <id>`, `--to <id>`, `--depth 10`, `--project-id` |
| `entity inheritance <id>` | `--project-id` — class parents |
| `entity implementations <id>` | `--project-id` — class implementors |
| `entity search <query>` | `[--project-id]`, `--project-path`, `--limit/-l 20`, `--kind <entity-kind>` — FTS5 over symbol names |

```bash
cce-cli entity function sym_ab12cd34 -P 1 --format json
cce-cli entity callers sym_ab12cd34 -P 1 --limit 50 --exclude-tests true
cce-cli entity call-chain sym_ab12cd34 -d up --max-depth 5 -P 1
cce-cli entity search "OrderController" -P 1 --kind class
```

## Graph traversal

All graph commands require `--project-id`. Shared filter flags: `--domains <comma>`, `--relation-types <comma>`, `--include-external true` (default).

| Command | Flags |
|---|---|
| `graph ego <id>` | `--depth 2`, `--direction in\|out\|both` (default both), `--offset 0`, `--limit 2000` + shared filters |
| `graph path` | `--from <seed>`, `--to <seed>`, `--depth 10` + shared filters |
| `graph subgraph <ids>` | positional comma-separated stable IDs, `--offset`, `--limit 2000` + shared filters |
| `graph components` | `--offset`, `--limit 2000` + shared filters |
| `graph communities` | `--offset`, `--limit 2000`, `--resolution 1.0`, `--hub-percentile <0..100>` + shared filters |
| `graph export` | `--limit 2000`, `--offset` + shared filters — full node-link JSON |
| `graph impact <file>` | positional project-relative file path |
| `graph entity-impact <id>` | positional seed, `--max-depth 10`, `--scope entity\|file` |
| `graph cycles` | `--level entity\|file`, `--limit 100` |
| `graph structural <id>` | positional seed, `--kind <relation-family>` (required), `--direction out\|in`, `--limit 200` |
| `graph module <file>` | positional file path — imports, exports, caller files |

```bash
cce-cli graph ego sym_ab12cd34 -P 1 --depth 2 --direction out --format json
cce-cli graph path --from "src/order.rs#place_order" --to "src/payment.rs#charge" -P 1
cce-cli graph impact src/services/order.rs -P 1
cce-cli graph cycles --level file --limit 20 -P 1
```

## Contract queries (framework semantics: routes, DTOs, SQL, channels, frontend bindings)

| Command | Flags |
|---|---|
| `graph contract-nodes` | `--kind <node-kind>` (empty = all), `--offset 0`, `--limit 500` |
| `graph contract-node <node>` | positional node ID, `--limit 500` (edges per direction) |
| `graph contract-impact <node>` | positional node ID, `--depth 3` |
| `graph contract-unresolved` | `--offset 0`, `--limit 500` — references the resolver could not bind |

```bash
cce-cli graph contract-nodes -P 1 --kind route --format json
cce-cli graph contract-node 42 -P 1
cce-cli graph contract-impact 42 -P 1 --depth 3
```

## Tools (stateless parsing utilities)

| Command | Flags |
|---|---|
| `tools compress` | `--file-path <path>` (required), `--include-entities`, `--include-groups` |
| `tools batch-compress` | `--file-path <path>` (repeatable), `--include-entities`, `--include-groups`, `--max-concurrency <n>` |
| `tools diagnose` | `--code <text>` (required), `--language <str>`, `--file-name <str>`, `--include-ast` |
| `tools symbols` | `--paths <path>` (repeatable), `-P <i64>` |
| `tools references` | `--path <file>` (required), `--line <n>` (0-based, required), `--column <n>`, `--symbol <name>` (alternative to path/line), `--context-lines <n>`, `--include-snippet <bool>`, `--include-entity-info <bool>`, `-P <i64>` |
| `tools definition` | `--path <file>` (required), `--line <n>` (required), `--column`, `--symbol`, `--include-body`, `-P <i64>` |
| `tools keyword-search` | `--query/-q <text>` (required), `-P <i64>`, `--top-n/-n 10`, `--offset 0`, `--term-operator or\|and`, `--epoch <i64>` |
| `tools fold` | `--text <raw>` (required), `--language`, `--file-name`, `--max-tokens`, `--mode detailed\|minimal` |
| `tools fold-batch` | `--items <raw>` (repeatable), `--languages`, `--file-names`, `--item-max-tokens`, `--item-modes` (index-aligned with --items), global `--language`, `--max-tokens`, `--mode`, `--max-concurrency` |

```bash
cce-cli tools fold --text "$(cat src/parser/mod.rs)" --language rust --max-tokens 800
cce-cli tools keyword-search -q "checkpoint manager" -P 1 -n 20
```

## Summaries

`summary generate [--file-paths <path>]... [--directory-paths <dir>]... [--extensions <list>]... [--exclude-dirs <dir>]... [--respect-gitignore]` — generate temporary file summaries without storage. Max 100 files per invocation.

```bash
cce-cli summary generate --file-paths src/main.rs --file-paths src/lib.rs
cce-cli summary generate --directory-paths src/parser --extensions rs --respect-gitignore
```

## Wiki export (see repowiki-wcp skill for the full workflow)

| Command | Flags |
|---|---|
| `wiki context` | `-P <i64>` (required), `--sections <comma>`, `--module <label>`, `--files <comma>`, `--file-limit/--file-offset`, `--entity-limit/--entity-offset`, `--expected-data-epoch <i64>`, `--expected-relation-epoch <i64>`, `--include-snippets`, `--no-mermaid`, `--external-deps-mode symbol\|package`, `--output <file>` |
| `wiki diff` | `-P <i64>` (required), `--baseline <file>` (JSON array of `{path, content_hash}`; omitted = server-side baseline) |

## Storage, diagnostics, admin

| Command | Flags |
|---|---|
| `storage status` | — |
| `storage stats` | `-P <i64>` — file/entity counts; the freshness check |
| `storage clear` | `-P <i64>`, `--vectors true`, `--bm25 true`, `--relations true`, `--cache true` (all default true) |
| `storage delete-file` | `-P <i64>`, positional `<path>` |
| `storage delete-entity` | `-P <i64>`, positional `<entity-id>` |
| `storage batch-delete` | `-P <i64>`, `--files <comma>`, `--entities <comma>` |
| `health check` | unified check of all external services |
| `health qdrant` / `health embedding` / `health bm25` | per-service detail |
| `health queue-status` / `queue-process` / `queue-clear` | retry queue |
| `health dead-list` / `dead-clear` | dead retry-queue entries |
| `health admission-stats` | admission counters, per-token audit |
| `config reload -P <i64>` / `config info` / `config validate` | configuration management |
| `watch start -P <i64> --path <dir> [--extensions <list>] [--debounce 500]` / `watch stop -P <i64>` / `watch status -P <i64>` | server-side directory watch |
| `metrics prometheus` / `metrics json` | metrics export |
| `metrics history [--from <rfc3339>] [--to] [--metric <name>] [--project-id] [--operation-type]` | metrics history |
| `metrics cleanup [--all] [--before <rfc3339>] [--keep-days 30]` | prune metrics |
| `gateway sync -P <i64> --path <dir> [--extensions] [-x] [--gitignore=<bool>] [--no-commit] [--compress=<bool>] [--cache-file] [--health-file] [--token]` | push local files to remote host |
| `gateway watch` | same flags plus `--interval-secs`, `--adaptive-interval=<bool>`; resident incremental push loop |

## Environment variables

| Variable | Used by |
|---|---|
| `CCE_SERVER_URL` | default `--server` value |
| `CCE_API_TOKEN` | admission token for push/gateway modes |
| `CCE_CONFIG` | config file path (via `server run --config`) |
| `CCE_GATEWAY_CACHE_FILE` / `CCE_GATEWAY_HEALTH_FILE` / `CCE_GATEWAY_COMPRESS` | gateway defaults |
