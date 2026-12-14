# Query Routing

Pick the narrowest primitive for the intent. CLI syntax first, MCP tool in parentheses. Symbol seeds (`<id>`) accept a stable ID, `file#name`, or a bare name; MCP tools always take the stable ID.

| Intent | Command |
|---|---|
| Find code by meaning | `search query -t hybrid` (`search`) |
| Find exact identifiers | `entity search <query>` or `search query -t bm25` (`keyword_search`) |
| Find files by name | MCP `file_search`; CLI: `search query -t vector --directory` or shell globbing |
| Several intents at once | `agg-search --bm25 … --vector …` (`aggregated_search`) |
| Definition of one symbol | `entity function <id>` (`entity_detail`) |
| What does it call / who calls it (one hop) | `entity calls` / `entity callers <id>` (`entity_callees` / `entity_callers`) |
| Directed chain of calls | `entity call-chain <id> -d up\|down` (`call_chain`) |
| Reachability between two symbols | `entity call-path --from --to` (CLI only) |
| Class hierarchy | `entity inheritance` / `entity implementations <id>` (CLI only) |
| Bounded neighborhood | `graph ego <id> --depth N` (`graph_ego`) |
| Imports / exports / caller files of one file | `graph module <file>` (`graph_module`) |
| Shortest path between two entities | `graph path --from --to` (CLI only) |
| Induced subgraph / components / communities | `graph subgraph` / `graph components` / `graph communities` (CLI only) |
| Blast radius of a file or entity change | `graph impact <file>` / `graph entity-impact` (CLI only) |
| Cyclic dependencies | `graph cycles` (CLI only) |
| Typed structural relations of one entity | `graph structural <id> --kind <family>` (CLI only) |
| Routes, DTOs, SQL, channels, frontend bindings | `graph contract-nodes` / `graph contract-node` / `graph contract-impact` / `graph contract-unresolved` (CLI only) — use for framework-level questions spanning backend and frontend artifacts |
| Symbol skeleton of one file | MCP `file_outline` |
| Source window of one file | MCP `read_file` (bounded, line-numbered) |
| Skeleton of raw text without project context | MCP `fold` / `fold_batch`, CLI `tools fold` / `tools fold-batch` |
| File-level prose summary | `summary generate` |
| References / definition at a source location | `tools references` / `tools definition` (CLI only) |
| Bulk export for documentation generation | `wiki context` — switch to the repowiki-wcp skill |

## Routing rules

1. Prefer the **narrowest** primitive: a definition question needs `entity_detail`, not search; a one-hop question needs `entity_callees`, not `graph_ego`.
2. Join everything through the **stable symbol ID** returned by search and lookup tools; re-resolve with `entity search` when only a name is known.
3. Filter early (`--directory`, `directory_prefix`, categories, content types) instead of post-filtering large result sets.
4. Multi-intent questions go through `aggregated_search`/`agg-search` so sub-queries share one snapshot and rerank pass.
5. When the CLI-only primitives above are needed, switch transport: the MCP surface deliberately excludes them.
