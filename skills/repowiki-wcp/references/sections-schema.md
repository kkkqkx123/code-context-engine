# Section Semantics

Absent section selection means full package; named selections return subsets with case-insensitive names.

## Manifest

Project identity, root path, data generation, relation snapshot generation, entity generation, and whether they belong to one publication. A false alignment flag means cross-generation data; refetch or explicitly downgrade. Includes per-language counts, file and entity totals, effective external dependency mode, snippet flag, top-level relation generation, and optional staleness detail.

## Files

One entry per file with path, language, category code, content hash, and entry-candidate hint. Hashes drive invalidation; category and entry hints are heuristic only.

## Entities

One entry per symbol with stable identifier, name, kind, scoped name, signature, owning file, one-based line range, and doc comment. Snippets appear only when explicitly enabled and carry line and character caps. The stable identifier joins graph and relation tools. Oversize catalogs truncate with a flag.

## Dependency graph

Nodes are the sorted project files participating in at least one edge. Edges carry source file, destination file, raw target as written, relation string, coarse domain, and external marker; external edges leave the destination empty. Includes per-file exported symbol identifiers. Over-limit edges truncate with a flag and must not be treated as complete topology.

## External dependencies

Symbol aggregation is default, package aggregation is optional via configuration and request override. Entries carry aggregate name, external class, sorted referencing files, and sorted relation strings. Over-limit entries truncate with a flag.

## Metrics

Per-file aggregates of entity graph scores: summed importance, mean degree centrality, and entity count. Used for ranking and reading order, not as quality verdicts.

## Clusters

Community partition projected onto files, largest first. Projection may overlap; one file may belong to several communities and must never be read as a directory tree. Each entry carries files, entity count, intra-community density, hub file, and membership fingerprint. Includes heaviest-first cross-community edges and low-cohesion markers. Community and cross-edge lists truncate independently with flags.

## Reading path

Deterministically derived file order from entry candidates and importance ranking. Each entry carries path, selection reason, and importance component. Reasons distinguish entry candidates from rank order only.

## Mermaid skeletons

Deterministic file-level and top-directory module skeletons. A truncation flag covers edge caps and builds from truncated edges. Skeletons seed architecture diagrams; narration adds labels and layering.

## Selection semantics

Module filters match the first path segment exactly or a separator-terminated prefix with normalized separators. File filters are exact path sets intersected with module filters. Limits and offsets page after filtering. Request overrides win over server configuration for dependency mode, snippets, and skeletons. Expected generations pin pages; omitted expectations skip validation.
