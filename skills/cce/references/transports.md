# Transports

## MCP for interactive exploration

Read-only profile is the default. Budgets are enforced server side per call, per page, and per run; exhaustion degrades to package-only data with confidence annotation rather than retry. Full graph export never enters the interactive surface.

## CLI for batch and automation

CLI subcommands are the only documented entry for bulk export, bulk indexing, and scripted pipelines. Structured output suits parsing and archiving, human tables suit inspection, and file output suits large payloads that must not enter the context window.

## Common rules

One project identifier per run. One server address per run. Large results go to files. Direct HTTP calls and frontend scraping are out of scope for skills.
