# Pitfalls

## Mixed generations

Missing expected generations or ignored false alignment silently mixes two index generations. Record both generations from the first package and carry them on every later page.

## Truncation as completeness

Ignoring truncation flags on edges, entities, external dependencies, communities, cross edges, or skeletons turns samples into false completeness. Declare sampling whenever a flag is set.

## Clusters as directories

Reading overlapping community projections as exclusive directories, or deleting low-cohesion communities outright. Allow multi-membership and treat low cohesion as a merge caution.

## Baseline misuse

Expecting slices to refresh the project baseline, or expecting generation echoes from explicit one-off baselines. Only unfiltered exports refresh the server baseline; pipelines use the empty baseline.

## Snippet and skeleton misuse

Expecting snippets without enabling them, or publishing skeletons as final diagrams. Enable snippets only to save recall at larger package cost; always pass skeletons through narration.

## Unbounded recall

Using write operations, moving full graph export into recall, or retrying past budget exhaustion. Keep recall read-only, keep bulk volume in batch exports, and fall back to package-only data with confidence labels.

## Direct transport

Calling internal HTTP endpoints directly or consuming the machine contract in the frontend. Use the two public CLI subcommands for export and invalidation.
