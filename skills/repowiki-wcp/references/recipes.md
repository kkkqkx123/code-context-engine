# Recipes

All recipes share one constraint: pin one package version per run, filter before paging, plan large repos before slicing.

## Overview

Fetch manifest and reading path, add file listing only for scale confirmation. Recall budget may be zero; generate directly from language stats, totals, and reading order. Declare incomplete dependency information when staleness detail is present.

## Module page

Filter by module label or exact file set, fetching files, entities, dependency subgraph, and metrics for that scope only. Verify key claims with outlines and bounded file reads under a per-page budget, then stop without expanding unrelated neighbors.

## Architecture diagram

Fetch dependency graph, clusters, metrics, and skeletons. Layer directly from deterministic skeletons and community partition; add labels and hierarchy only. Zero recall is ideal; bounded neighborhoods verify key edges at most.

## Reading guide

Draft from reading path and metric order with entry candidates as starts. Small semantic searches may add topical entries without changing the deterministic order.

## Large catalog

Confirm scale from the manifest, then page files and entities with limits and offsets. Return first-response generations as expected generations on every later page; on drift failure, relist and resume. Treat any truncation flag as sampling and declare incompleteness.

## Incremental regeneration

Diff first. Empty baseline uses the server baseline for pipelines; explicit hash arrays serve one-off comparisons without generation echo. Changes classify as added, changed, or removed. Affected files add one-hop dependency neighbors to changed files; affected modules map to module pages. Regenerate affected module pages and architecture pages on dependency change only; keep the rest. Full unfiltered exports refresh the server baseline; slices do not.
