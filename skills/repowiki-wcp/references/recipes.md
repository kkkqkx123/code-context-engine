# Recipes

Shared constraints: pin one package version per run (`--expected-data-epoch` / `--expected-relation-epoch` from the first response), filter before paging, plan large repos before slicing. Command syntax: [cli reference](cli.md).

## Overview page

```bash
cce-cli wiki context -P 1 --sections reading_path,metrics
```

The manifest is always part of the response. Add `files` only for scale confirmation. Recall budget may be zero; generate directly from language stats, totals, and the reading path. Declare incomplete dependency information when the manifest carries staleness detail.

## Module page

```bash
cce-cli wiki context -P 1 --module <label> \
  --sections files,entities,dep_graph,metrics \
  --expected-data-epoch <d> --expected-relation-epoch <r> \
  --file-limit 200 --file-offset 0
```

Fetch files, entities, dependency subgraph, and metrics for that scope only. Verify key claims with MCP `file_outline` and `read_file` under a per-page budget, then stop without expanding unrelated neighbours.

## Architecture diagram

```bash
cce-cli wiki context -P 1 --sections dep_graph,clusters,metrics,mermaid
```

Layer directly from deterministic skeletons and community partition; add labels and hierarchy only. Zero recall is ideal; bounded `graph_ego` calls verify key edges at most. Pass `--no-mermaid` only when the generator rebuilds diagrams from raw edges.

## Reading guide

Draft from the `reading_path` section and metric order with entry candidates as starts. Small `keyword_search`/`search` calls may add topical entries without changing the deterministic order.

## Large catalog

Confirm scale from the manifest, then page with `--file-limit` / `--file-offset` / `--entity-limit` / `--entity-offset`. Return the first response's epochs as the pin flags on every later page; on drift failure, relist and resume. Treat any truncation flag as sampling and declare incompleteness. Use `--output <file>` when the package would flood the context window.

## Incremental regeneration

```bash
# Daily pipeline: server-side baseline
cce-cli wiki diff -P 1 --format json
# One-off: explicit baseline snapshot
cce-cli wiki diff -P 1 --baseline baseline.json --format json
```

Changes classify as added, changed, or removed. Affected files add one-hop dependency neighbours to changed files; affected modules map to module pages. Regenerate affected module pages and architecture pages on dependency change only; keep the rest. Full unfiltered exports refresh the server baseline; slices do not.
