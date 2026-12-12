<script lang="ts">
	import { errorMessage } from '$lib/utils/errors';
	import PageHeader from '$lib/components/ui/PageHeader.svelte';
	import ErrorBanner from '$lib/components/ui/ErrorBanner.svelte';
	import Card from '$lib/components/ui/Card.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import Tabs from '$lib/components/ui/Tabs.svelte';
	import Notice from '$lib/components/ui/Notice.svelte';
	import Input from '$lib/components/ui/Input.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';
	import InlineError from '$lib/components/ui/InlineError.svelte';
	import Toggle from '$lib/components/ui/Toggle.svelte';
	import {
		summaryApi,
		type SummaryResponse,
		type SummaryRequest,
	} from '$lib/api/summary';

	let activeTab = $state<'single' | 'batch' | 'directory'>('single');
	let filePath = $state('');
	let result = $state<SummaryResponse | null>(null);
	let loading = $state(false);
	let error = $state<string | null>(null);

	// Batch mode
	let filePathsText = $state('');
	let filePaths = $derived(
		filePathsText
			.split('\n')
			.map((s) => s.trim())
			.filter((s) => s),
	);

	// Directory mode
	let directoryPath = $state('');
	let directoryExtensions = $state('rs,py,ts,js,go');
	let directoryExcludeDirs = $state('node_modules,target,.git');
	let respectGitignore = $state(true);

	async function handleGenerate() {
		loading = true;
		error = null;
		result = null;

		try {
			const request: SummaryRequest = {};

			if (activeTab === 'single') {
				request.file_paths = [filePath];
			} else if (activeTab === 'batch') {
				if (filePaths.length === 0) {
					error = 'Please enter at least one file path';
					loading = false;
					return;
				}
				request.file_paths = filePaths;
			} else {
				if (!directoryPath) {
					error = 'Please enter a directory path';
					loading = false;
					return;
				}
				request.directory_paths = [directoryPath];
				request.extensions = directoryExtensions
					.split(',')
					.map((s) => s.trim())
					.filter((s) => s);
				request.exclude_dirs = directoryExcludeDirs
					.split(',')
					.map((s) => s.trim())
					.filter((s) => s);
				request.respect_gitignore = respectGitignore;
			}

			result = await summaryApi.generate(request);
		} catch (e) {
			error = errorMessage(e) || 'Failed to generate summary';
		} finally {
			loading = false;
		}
	}

	function formatMs(ms: number): string {
		if (ms < 1000) return `${ms}ms`;
		return `${(ms / 1000).toFixed(2)}s`;
	}
</script>

<svelte:head>
	<title>Summary Generator - Code Context Engine</title>
</svelte:head>

<div class="page">
	<div class="container">
		<PageHeader
			title="Summary Generator"
			subtitle="Generate natural language summaries of code files"
			scope="global"
		/>

		{#if error}
			<ErrorBanner message={error} onDismiss={() => (error = null)} />
		{/if}

		<!-- Input Card -->
		<Card
			title="Summary Input"
			subtitle="Select files or directories to summarize"
		>
			<Tabs
				variant="underline"
				label="Summary input modes"
				active={activeTab}
				tabs={[
					{ id: 'single', label: 'Single File' },
					{ id: 'batch', label: 'Batch Files' },
					{ id: 'directory', label: 'Directory Scan' },
				]}
				onSelect={(id) => (activeTab = id as typeof activeTab)}
			/>

			<!-- Single File Mode -->
			{#if activeTab === 'single'}
				<div class="input-group">
					<label class="form-label" for="file-path">File Path</label>
					<Input
						id="file-path"
						type="text"
						bind:value={filePath}
						placeholder="/path/to/file.rs"
					/>
				</div>
			{/if}

			<!-- Batch Mode -->
			{#if activeTab === 'batch'}
				<div class="input-group">
					<label class="form-label" for="file-paths"
						>File Paths (one per line)</label
					>
					<textarea
						id="file-paths"
						class="text-input"
						bind:value={filePathsText}
						placeholder="/path/to/file1.rs\n/path/to/file2.ts"
						rows="6"></textarea>
					<span class="field-hint">{filePaths.length} file(s) entered</span>
				</div>
			{/if}

			<!-- Directory Mode -->
			{#if activeTab === 'directory'}
				<div class="input-group">
					<label class="form-label" for="dir-path">Directory Path</label>
					<Input
						id="dir-path"
						type="text"
						bind:value={directoryPath}
						placeholder="/path/to/project"
					/>
				</div>
				<div class="input-row">
					<div class="input-group">
						<label class="form-label" for="dir-ext"
							>Extensions (comma-separated)</label
						>
						<Input
							id="dir-ext"
							type="text"
							bind:value={directoryExtensions}
							placeholder="rs,py,ts,js,go"
						/>
					</div>
					<div class="input-group">
						<label class="form-label" for="dir-exclude"
							>Exclude Dirs (comma-separated)</label
						>
						<Input
							id="dir-exclude"
							type="text"
							bind:value={directoryExcludeDirs}
							placeholder="node_modules,target,.git"
						/>
					</div>
				</div>
				<div class="input-group checkbox-group">
					<Toggle
						checked={respectGitignore}
						label="Respect .gitignore"
						onchange={(e) => (respectGitignore = e.checked)}
					/>
				</div>
			{/if}

			<div class="generate-actions">
				<Button onclick={handleGenerate} disabled={loading}>
					{#if loading}Generating...{:else}Generate Summary{/if}
				</Button>
			</div>
		</Card>

		<!-- Results -->
		{#if result}
			<Card
				title="Summary Results"
				subtitle={`${result.success_count} of ${result.total_files} files succeeded`}
			>
				<div class="result-summary">
					<div class="result-stat">
						<span class="stat-label">Success</span>
						<span class="stat-value">{result.success_count}</span>
					</div>
					<div class="result-stat">
						<span class="stat-label">Failed</span>
						<span class="stat-value">{result.failed_count}</span>
					</div>
					<div class="result-stat">
						<span class="stat-label">Time</span>
						<span class="stat-value">{formatMs(result.elapsed_ms)}</span>
					</div>
				</div>

				{#if (result.warnings ?? []).length > 0}
					{#each result.warnings ?? [] as warn (warn)}
						<Notice variant="warning" message={warn} />
					{/each}
				{/if}

				{#if result.summaries.length > 0}
					<div class="summary-list">
						{#each result.summaries as item (item.file_path)}
							<details class="summary-item">
								<summary class="summary-header">
									<span class="summary-file">{item.file_path}</span>
									<Badge label={item.language} variant="info" />
									{#if !item.success}
										<Badge label="Failed" variant="danger" />
									{/if}
								</summary>
								<div class="summary-body">
									{#if !item.success && item.error}
										<InlineError message={`Error: ${item.error}`} />
									{:else}
										<p class="summary-text">{item.summary}</p>
										<div class="summary-meta">
											<span>{item.entity_count} entities</span>
											<span>{item.line_count} lines</span>
											{#if item.tags.length > 0}
												<span>Tags: {item.tags.join(', ')}</span>
											{/if}
											<span>Importance: {item.importance_level}</span>
										</div>
										{#if item.main_entities.length > 0}
											<div class="summary-entities">
												<h4 class="mono-label">Entities</h4>
												<ul>
													{#each item.main_entities as entity (entity)}
														<li>{entity}</li>
													{/each}
												</ul>
											</div>
										{/if}
										{#if item.imports.length > 0}
											<div class="summary-entities">
												<h4 class="mono-label">Imports</h4>
												<ul>
													{#each item.imports.slice(0, 20) as imp (imp)}
														<li>{imp}</li>
													{/each}
													{#if item.imports.length > 20}
														<li class="more">
															... and {item.imports.length - 20} more
														</li>
													{/if}
												</ul>
											</div>
										{/if}
									{/if}
								</div>
							</details>
						{/each}
					</div>
				{/if}
			</Card>
		{/if}
	</div>
</div>

<style>
	.input-group {
		margin-bottom: var(--space-md);
	}

	.input-row {
		display: grid;
		grid-template-columns: 1fr 1fr;
		gap: var(--space-md);
	}

	.field-hint {
		font-family: var(--font-mono);
		font-size: var(--text-xs);
		color: var(--gray-500);
		margin-top: var(--space-2xs);
		display: block;
	}

	.checkbox-group {
		margin-top: var(--space-xs);
	}

	.generate-actions {
		display: flex;
		justify-content: flex-end;
		margin-top: var(--space-lg);
		padding-top: var(--space-md);
		border-top: var(--border-muted);
	}

	.result-summary {
		display: grid;
		grid-template-columns: repeat(3, 1fr);
		gap: var(--space-md);
		margin-bottom: var(--space-lg);
	}

	.result-stat {
		padding: var(--space-sm);
		border: var(--border-muted);
		display: flex;
		flex-direction: column;
		align-items: center;
		gap: var(--space-2xs);
	}

	.summary-list {
		display: flex;
		flex-direction: column;
		gap: var(--space-sm);
	}

	.summary-item {
		border: var(--border-muted);
		overflow: hidden;
	}

	.summary-header {
		display: flex;
		align-items: center;
		gap: var(--space-md);
		padding: var(--space-sm) var(--space-md);
		cursor: pointer;
		background: var(--gray-50);
		font-family: var(--font-mono);
		font-size: var(--text-md);
	}

	.summary-header:hover {
		background: var(--gray-100);
	}

	.summary-file {
		flex: 1;
		font-weight: 700;
	}

	.summary-body {
		padding: var(--space-md);
		border-top: var(--border-muted);
	}

	.summary-text {
		line-height: var(--leading-relaxed);
		margin-bottom: var(--space-md);
		color: var(--gray-700);
	}

	.summary-meta {
		display: flex;
		gap: var(--space-md);
		font-family: var(--font-mono);
		font-size: var(--text-md);
		color: var(--gray-500);
		margin-bottom: var(--space-md);
	}

	.summary-entities h4 {
		font-size: var(--text-md);
		color: var(--gray-600);
		margin-bottom: var(--space-xs);
	}

	.summary-entities ul {
		list-style: none;
		padding: 0;
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-2xs);
	}

	.summary-entities li {
		padding: var(--space-2xs) var(--space-xs);
		background: var(--gray-50);
		border: var(--border-muted);
		font-family: var(--font-mono);
		font-size: var(--text-sm);
	}

	.summary-entities li.more {
		color: var(--gray-500);
		font-style: italic;
		border-style: dashed;
	}

	@media (max-width: 768px) {
		.input-row {
			grid-template-columns: 1fr;
		}

		.result-summary {
			grid-template-columns: 1fr;
		}
	}
</style>
