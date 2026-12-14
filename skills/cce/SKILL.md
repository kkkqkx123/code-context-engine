---
name: cce
description: 'Use Code Context Engine (CCE) for project-aware code understanding via CLI or MCP. Use when the task needs indexed search, symbol lookup, call chains, dependency graphs, contract queries, file summaries, or project and index administration. For multi-page RepoWiki documentation from a bulk export, prefer repowiki-wcp instead.'
---

# CCE (Code Context Engine)

CCE is a server + CLI application that indexes a codebase into entities (tree-sitter AST), builds a relation graph (calls, imports, dependencies, contract edges), and exposes it through two surfaces over one HTTP engine:

- **CLI** (`cce-cli`) — batch work, automation, large payloads, structured/JSON output.
- **MCP** (`cce-cli mcp stdio|http`) — interactive exploration with a read-only tool profile and server-side budgets.

Deterministic static analysis is the source of truth; narrative and judgment stay with the caller.

## Quick start (one-time setup)

```bash
# 1. Start the engine (foreground; or use `server start` for background)
cce-cli server start --config /path/to/config.toml

# 2. Register the project you want to query
cce-cli project create --path /repo/under/analysis --name my-project
# → returns a project id; pass it as --project-id (or global -P) everywhere

# 3. Index it (full pass)
cce-cli index run -P 1 --path /repo/under/analysis

# 4. Verify before trusting any answer
cce-cli storage stats -P 1
```

Every business command is an HTTP client call against `--server` (default `http://127.0.0.1:9000`, override with env `CCE_SERVER_URL`).

## Global CLI flags (apply to every command)

| Flag | Default | Purpose |
|---|---|---|
| `-s, --server <URL>` | `http://127.0.0.1:9000` (env `CCE_SERVER_URL`) | Engine address |
| `-f, --format <table\|json\|plain>` | `table` | Output format; use `json` for parsing |
| `-v, --verbose` | off | Extra progress output |
| `-P, --project-id <i64>` | none | Global project scope; replaces per-command `--project-id` |

## Which surface, which command

Resolve intent → command with [query routing](references/query-routing.md). Full parameter lists and examples:

- [CLI reference](references/cli.md) — every subcommand, every flag, copy-paste examples.
- [MCP reference](references/mcp.md) — all 18 tools, JSON input schemas, profiles, budgets.

## Decision rules

1. **Interactive exploration** → MCP tools under the read-only profile. **Batch/automation/large output** → CLI with `--format json` and `--output`-style file redirection.
2. **Never call HTTP endpoints directly** — they are internal transport for the CLI. Never scrape the frontend; it is an operator console, not a machine contract.
3. **Freshness before answers** — check `storage stats -P <id>` (or MCP `get_project`) before trusting results. Empty counts mean run `index run` first. Treat every `relation_epoch` field as an invalidation signal for cached graph answers.
4. **One project identifier per run** — resolve it once via `project list` / `project get` (MCP `list_projects` / `get_project`), then reuse.
5. **Write operations are explicit** — only `index run`/`index incremental` (CLI) and `index_project`/`incremental_index` (MCP, full profile) mutate state; a read never implies a write.
6. **Truncated answers are samples** — offset/limit pagination and truncation flags mean the result is not the complete set; say so.
7. **Stable symbol IDs are the join key** — `search`/`entity search` produce `sym_…` IDs; pass them into `entity`, `graph`, and MCP relation tools. CLI seeds also accept `file#name` or a bare name.
