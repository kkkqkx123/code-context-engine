# Section Semantics

Absent `--sections` means the full package; named selections return subsets (case-insensitive names). Every list section can truncate independently — flags always accompany truncation.

## Manifest

Project identity, root path, `index_epoch`, `entity_epoch`, `relation_epoch`, and `epoch_aligned` (whether the data and relation generations belong to one publication). A false `epoch_aligned` means cross-generation data; refetch or explicitly downgrade. Also carries per-language counts, file and entity totals (`file_count`, `entity_count`), effective external dependency mode, snippet flag, and optional staleness detail.

## Files

One entry per file: path, language, category code, content hash, entry-candidate hint. Hashes drive invalidation (`wiki diff` compares them); category and entry hints are heuristic only.

## Entities

One entry per symbol: stable identifier, name, kind, scoped name, signature, owning file, one-based line range, doc comment. Snippets appear only when `--include-snippets` is set and carry line and character caps. The stable identifier joins graph and relation tools. Oversize catalogs truncate with a flag.

## Dependency graph (`dep_graph`)

Nodes are the sorted project files participating in at least one edge. Edges carry source file, destination file, raw target as written, relation string, coarse domain, and external marker; external edges leave the destination empty. Includes per-file exported symbol identifiers. Over-limit edges truncate with a flag and must not be read as complete topology.

## External dependencies (`external_deps`)

Symbol aggregation is default; package aggregation via configuration or `--external-deps-mode package`. Entries carry aggregate name, external class, sorted referencing files, and sorted relation strings. Over-limit entries truncate with a flag.

## Metrics

Per-file aggregates of entity graph scores: summed importance, mean degree centrality, entity count. Used for ranking and reading order, not as quality verdicts.

## Clusters

Community partition projected onto files, largest first. Projection may overlap: one file can belong to several communities and must never be read as a directory tree. Each entry carries files, entity count, intra-community density, hub file, membership fingerprint; heaviest-first cross-community edges and low-cohesion markers accompany the list. Community and cross-edge lists truncate independently.

## Reading path

Deterministically derived file order from entry candidates and importance ranking. Each entry carries path, selection reason, and importance component. Reasons distinguish entry candidates from rank order only.

## Mermaid skeletons

Deterministic file-level and top-directory module skeletons. A truncation flag covers edge caps and skeletons built from truncated edges. Skeletons seed architecture diagrams; narration adds labels and layering. Omitted entirely when `--no-mermaid` is passed.

## Selection semantics

Module filters match the first path segment exactly or a separator-terminated prefix with normalized separators. File filters are exact path sets intersected with module filters. Limits and offsets page after filtering, so pages stay consistent under one filter. Request overrides win over server configuration for dependency mode, snippets, and skeletons. `--expected-data-epoch` / `--expected-relation-epoch` pin pages; omitted expectations skip validation.
