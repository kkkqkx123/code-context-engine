---
name: cce
description: 'Use Code Context Engine for project-aware code understanding via CLI or MCP. Use when the task needs indexed search, symbol lookup, call chains, dependency graphs, file summaries, or project and index administration. For multi-page RepoWiki documentation from a bulk export, prefer repowiki-wcp instead.'
---

# CCE

Project-aware code index and query layer. Deterministic static analysis is the source of truth; narrative and judgment stay with the caller.

Requires the `repowiki-wcp` skill only for bulk documentation generation. All other code questions stay here.

## Transport selection

Two surfaces, one engine. Details in [transports](references/transports.md).

- Interactive exploration uses MCP tools under the read-only profile with server-side budgets.
- Batch work, automation, and large payloads use CLI subcommands with structured output and file output for large results.
- Never call HTTP endpoints directly; they are internal transport for CLI.
- Frontend is an operator console, not a machine contract; skills never consume it.

## Project identity

Resolve the project identifier once per run via project listing and detail lookup, then reuse it for every scoped call. A global project option and a server URL environment override exist so per-call repetition is unnecessary. Requests without a project scope apply only to project-free utilities.

## Freshness before answers

Ensure the project is indexed before trusting results. Empty file and entity counts mean index first, then query or export. Treat relation epoch markers as invalidation signals for cached graph answers.

## Query routing

Pick the narrowest primitive for the intent. Details in [query routing](references/query-routing.md).

- Semantic and keyword search for locating code.
- Entity lookup for definition detail of one stable symbol.
- Graph traversal for callers, callees, chains, ego neighborhoods, and module relations.
- Fold and outline tools for skeletons; bounded file reads for source windows.
- Summaries for file-level natural language, not for whole-project narration.

## Shared contracts

Stable symbol identifiers join entities, graph nodes, and relation tools. File paths are project-relative and normalized. Paginated and truncated responses carry explicit flags; a truncated answer is a sample, never a complete set. Write operations are explicit and never implied by a read.
