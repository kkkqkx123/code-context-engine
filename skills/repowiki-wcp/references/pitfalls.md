# Pitfalls

## Mixed generations

Omitting `--expected-data-epoch` / `--expected-relation-epoch` on later pages, or ignoring a false `epoch_aligned`, silently mixes two index generations. Record both epochs from the first package and carry them on every subsequent call.

## Truncation as completeness

Ignoring truncation flags on edges, entities, external dependencies, communities, cross edges, or skeletons turns samples into false completeness. Declare sampling whenever a flag is set.

## Clusters as directories

Reading overlapping community projections as exclusive directories, or deleting low-cohesion communities outright. Allow multi-membership and treat low cohesion as a merge caution.

## Baseline misuse

Expecting sliced exports to refresh the project baseline, or expecting generation echoes from explicit one-off baselines. Only unfiltered `wiki context` exports refresh the server baseline; pipelines use `wiki diff` without `--baseline`, one-off comparisons pass `--baseline <file>`.

## Snippet and skeleton misuse

Expecting snippets without `--include-snippets`, or publishing Mermaid skeletons as final diagrams. Enable snippets only to save recall calls at larger package cost; always pass skeletons through narration.

## Unbounded recall

Using write tools (`index_project`, `incremental_index`), moving full graph export into recall, or retrying past budget exhaustion. Keep recall read-only and budgeted, keep bulk volume in `wiki context`, and fall back to package-only data with confidence labels.

## Direct transport

Calling internal HTTP endpoints directly or consuming the machine contract in the frontend. The public surface is exactly `cce-cli wiki context` and `cce-cli wiki diff`, plus budgeted MCP read tools for recall.
