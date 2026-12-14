---
name: repowiki-wcp
description: 'Generate multi-page RepoWiki documentation from a CCE Wiki Context Package. Use when producing a project overview, module page, architecture diagram, or reading guide from bulk deterministic analysis, or when invalidating wiki pages after code changes. For single-shot search, symbol lookup, or graph expansion, use the cce skill instead.'
---

# RepoWiki WCP

Orchestrates bulk package plus bounded recall plus staged narration. CCE supplies deterministic data only; prose, polish, and diagram beautification belong downstream.

Requires the `cce` skill for project discovery, transport selection, and query routing. This skill adds only slicing, pinning, invalidation, and narration rules.

Public entry is two CLI subcommands for context export and invalidation diff. HTTP stays internal transport, MCP carries recall only, frontend is out of scope.

## Flow

Plan pages first, then slice per page, pin one package version for the whole run, and invalidate by diff. Most pages need no recall; exhausted budgets degrade to package-only data with confidence labels.

Read [section semantics](references/sections-schema.md) for per-page slices, follow [recipes](references/recipes.md) for fetch order, then check [pitfalls](references/pitfalls.md).

## Fetch rules

Full export suits small repos. Large repos plan from manifest-style sections first, then filter by module or file set and page through limits and offsets. Filtering precedes pagination, so sections stay consistent under one filter.

Pin generations across pages: return the first response generations as expected generations on later pages. Fast failure on drift means relist and resume, never silently mix generations.

Only unfiltered exports refresh the server baseline; module slices never overwrite the project baseline. Daily pipelines use the empty server baseline; explicit baseline arrays serve one-off comparisons.

## Recall rules

Recall is read-only, bounded, and budgeted. Keyword and path retrieval covers grep, bounded file reads cover source windows, outlines cover skeletons, semantic search covers topical entry, relation and graph queries cover expansion. Full graph export never enters recall.

Budgets span single call, single page, and single run. Identical tool plus arguments plus snapshot results are cache hits. Exhaustion or failure stops recall and falls back to package-only generation.

## Output rules

Trace key claims to line-level locations using stable symbol identifiers and source ranges. Reuse deterministic graph skeletons for architecture layering. Treat entry candidates and reading order as drafts, not verdicts.
