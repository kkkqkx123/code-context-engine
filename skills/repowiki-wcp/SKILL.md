---
name: repowiki-wcp
description: 'Generate multi-page RepoWiki documentation from a CCE Wiki Context Package. Use when producing a project overview, module page, architecture diagram, or reading guide from bulk deterministic analysis, or when invalidating wiki pages after code changes. For single-shot search, symbol lookup, or graph expansion, use the cce skill instead.'
---

# RepoWiki WCP (Wiki Context Package)

Generate multi-page documentation from a deterministic bulk export instead of many interactive queries. Pipeline: **export package → plan pages → slice per page → pin epochs → narrate → invalidate by diff**.

Requires the `cce` skill for engine startup, project discovery, and the general CLI/MCP reference. This skill adds the wiki-specific interface, slicing, pinning, invalidation, and narration rules.

## Interface

The only public entry points are two CLI subcommands (full parameter list and examples: [cli reference](references/cli.md)):

```bash
cce-cli wiki context -P <project_id> [filters] [--output <file>]   # export the package
cce-cli wiki diff -P <project_id> [--baseline <file>]              # invalidation list
```

Recall (looking up details beyond the package during narration) runs through ordinary MCP read tools — never through direct HTTP or the frontend.

## Workflow

1. **Export** the package (full for small repos; sliced and paged for large ones — [recipes](references/recipes.md)).
2. **Read the manifest first.** Confirm `epoch_aligned` is true and record `index_epoch`/`entity_epoch` and `relation_epoch`; they pin the whole run.
3. **Plan pages** from the manifest (language stats, file/entity totals, reading path, clusters).
4. **Slice per page**: fetch only the sections a page needs with `--sections`, filtered by `--module`/`--files` and paged by `--file-limit/--file-offset/--entity-limit/--entity-offset`. Filtering precedes pagination, so slices stay consistent under one filter.
5. **Pin generations**: pass the first response's epochs as `--expected-data-epoch` / `--expected-relation-epoch` on every later page. Drift fails fast — relist and resume, never silently mix generations.
6. **Recall sparingly**: budgeted read-only MCP calls (outlines, bounded file reads, keyword search) to verify key claims. Recall calls carry `run_id`/`page_id`/`snapshot_epoch` metadata for budget tracking. Most pages need zero recall; exhausted budgets degrade to package-only data with confidence labels.
7. **Narrate** (see [output rules](#output-rules)) and record per-page source sections.
8. **Invalidate by diff** when code changes: `wiki diff` classifies files as added/changed/removed, maps affected modules to module pages, and lists the pages to regenerate.

## Section semantics

What each package section contains and its field names: [section schema](references/sections-schema.md).

## Known pitfalls

Mixed generations, truncation-as-completeness, clusters-as-directories, baseline misuse, snippet/skeleton misuse, unbounded recall: [pitfalls](references/pitfalls.md).

## Output rules

- Trace key claims to line-level locations using stable symbol identifiers and the source ranges carried in entity entries.
- Architecture diagrams start from the deterministic Mermaid skeletons and community clusters; narration adds labels, layering, and grouping — never invent topology.
- Entry candidates and reading order are drafts, not verdicts; say so.
- Declare sampling whenever any truncation flag is set, and declare incomplete dependency information when staleness detail is present.
