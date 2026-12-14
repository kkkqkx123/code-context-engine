# WCP CLI Reference

## `cce-cli wiki context` — export the Wiki Context Package

| Flag | Type / default | Purpose |
|---|---|---|
| `-P, --project-id <i64>` | required | Project to export |
| `--sections <comma>` | optional | Section subset, case-insensitive names: `files`, `entities`, `dep_graph`, `external_deps`, `metrics`, `clusters`, `reading_path`, `mermaid`. The `manifest` is always included and needs no selection |
| `--module <label>` | optional | Limit export to one module (first path segment or separator-terminated prefix) |
| `--files <comma>` | optional | Exact project-relative paths; intersected with `--module` |
| `--file-limit <usize>` / `--file-offset <usize>` | optional | Page files **after** filtering |
| `--entity-limit <usize>` / `--entity-offset <usize>` | optional | Page entities **after** filtering |
| `--expected-data-epoch <i64>` | optional | Pin data generation; server fails fast on drift |
| `--expected-relation-epoch <i64>` | optional | Pin relation snapshot generation; fails fast on drift |
| `--include-snippets` | flag, default off | Add short source snippets to entity entries (larger package, fewer recall calls) |
| `--no-mermaid` | flag, default off | Omit the deterministic Mermaid skeletons |
| `--external-deps-mode <symbol\|package>` | optional | Override external dependency aggregation |
| `--output <file>` | optional | Write the package as pretty JSON to a file instead of stdout |

Global flags apply as usual: `--format json` for machine parsing, `-s/--server`, `--verbose`.

```bash
# Full package for a small repo
cce-cli wiki context -P 1 --output wcp.json

# Manifest first: plan before slicing
cce-cli wiki context -P 1 --sections manifest,reading_path,metrics

# One module page: entities + dependency subgraph + skeletons, pinned epochs
cce-cli wiki context -P 1 --module order-service \
  --sections entities,dep_graph,mermaid \
  --expected-data-epoch 41 --expected-relation-epoch 7 \
  --file-limit 200 --file-offset 0 --output page-order.json

# Architecture page from clusters + skeletons
cce-cli wiki context -P 1 --sections clusters,mermaid,dep_graph
```

Response essentials: `manifest` (identity, `index_epoch`, `entity_epoch`, `relation_epoch`, `epoch_aligned`, per-language counts, `file_count`, `entity_count`, staleness detail) plus the requested sections. `epoch_aligned=false` means cross-generation data — refetch or explicitly downgrade.

## `cce-cli wiki diff` — page invalidation list

| Flag | Type / default | Purpose |
|---|---|---|
| `-P, --project-id <i64>` | required | Project to diff |
| `--baseline <file>` | optional | JSON file containing an array of `{path, content_hash}`; **omitted = server-side baseline** from the last unfiltered export or diff |

```bash
# Pipeline usage: compare against the server baseline
cce-cli wiki diff -P 1 --format json

# One-off comparison against an explicit snapshot
cce-cli wiki diff -P 1 --baseline baseline-2026-01-01.json --format json
```

Response fields: `changes[]` (each `{change: added|changed|removed, path}`), `affected_files[]`, `affected_modules[]`, `baseline_data_epoch`, `baseline_relation_epoch`.

Only unfiltered `wiki context` exports refresh the server baseline; sliced exports (`--module`, `--files`, `--sections`) never do. Explicit `--baseline` comparisons produce no generation echo.
