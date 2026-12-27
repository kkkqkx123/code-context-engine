<script lang="ts">
	import {
		createAppError,
		toAppError,
		type AppError,
	} from '$lib/utils/errors';
	import { t } from '$lib/i18n/locale.svelte';
	import PageHeader from '$lib/components/ui/PageHeader.svelte';
	import PageShell from '$lib/components/ui/PageShell.svelte';
	import ErrorBanner from '$lib/components/ui/ErrorBanner.svelte';
	import Card from '$lib/components/ui/Card.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import Tabs from '$lib/components/ui/Tabs.svelte';
	import Notice from '$lib/components/ui/Notice.svelte';
	import Input from '$lib/components/ui/Input.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';
	import KpiCard from '$lib/components/ui/KpiCard.svelte';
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
	let error = $state<AppError | null>(null);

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
					error = createAppError('INVALID_INPUT', t('summary.enterPaths'));
					loading = false;
					return;
				}
				request.file_paths = filePaths;
			} else {
				if (!directoryPath) {
					error = createAppError(
						'INVALID_INPUT',
						t('summary.enterDirectory'),
					);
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
			error = toAppError(e, t('summary.failed'));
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
	<title>{t('summary.headTitle')}</title>
</svelte:head>

<PageShell>
		<PageHeader
			title={t('summary.title')}
			subtitle={t('summary.subtitle')}
			scope="global"
		/>

		{#if error}
			<ErrorBanner
				message={error.message}
				code={error.code}
				hint={error.hint}
				onRetry={error.retryable ? () => void handleGenerate() : undefined}
				onDismiss={() => (error = null)}
			/>
		{/if}

		<!-- Input Card -->
		<Card title={t('summary.input')} subtitle={t('summary.inputSubtitle')}>
			<Tabs
				variant="underline"
				label={t('summary.modes')}
				active={activeTab}
				tabs={[
					{ id: 'single', label: t('summary.single') },
					{ id: 'batch', label: t('summary.batch') },
					{ id: 'directory', label: t('summary.directory') },
				]}
				onSelect={(id) => (activeTab = id as typeof activeTab)}
			/>

			<!-- Single File Mode -->
			{#if activeTab === 'single'}
				<div class="input-group">
					<label class="form-label" for="file-path"
						>{t('summary.filePath')}</label
					>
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
						>{t('summary.filePaths')}</label
					>
					<textarea
						id="file-paths"
						class="text-input"
						bind:value={filePathsText}
						placeholder="/path/to/file1.rs\n/path/to/file2.ts"
						rows="6"></textarea>
					<span class="field-hint"
						>{t('summary.filesEntered', { count: filePaths.length })}</span
					>
				</div>
			{/if}

			<!-- Directory Mode -->
			{#if activeTab === 'directory'}
				<div class="input-group">
					<label class="form-label" for="dir-path">{t('summary.dirPath')}</label
					>
					<Input
						id="dir-path"
						type="text"
						bind:value={directoryPath}
						placeholder="/path/to/project"
					/>
				</div>
				<div class="form-grid">
					<div class="input-group">
						<label class="form-label" for="dir-ext"
							>{t('summary.extensions')}</label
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
							>{t('summary.excludeDirs')}</label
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
						label={t('summary.gitignore')}
						onchange={(e) => (respectGitignore = e.checked)}
					/>
				</div>
			{/if}

			<div class="generate-actions">
				<Button onclick={handleGenerate} disabled={loading}>
					{#if loading}{t('summary.generating')}{:else}{t(
							'summary.generate',
						)}{/if}
				</Button>
			</div>
		</Card>

		<!-- Results -->
		{#if result}
			<div class="kpi-grid">
				<KpiCard
					label={t('summary.success')}
					value={String(result.success_count)}
				/>
				<KpiCard
					label={t('summary.failed')}
					value={String(result.failed_count)}
				/>
				<KpiCard
					label={t('summary.time')}
					value={formatMs(result.elapsed_ms)}
				/>
			</div>
			<Card
				title={t('summary.summaries')}
				subtitle={t('summary.summariesSubtitle', {
					success: result.success_count,
					total: result.total_files,
				})}
			>
				{#if (result.warnings ?? []).length > 0}
					{#each result.warnings ?? [] as warn (warn)}
						<Notice variant="warning" message={warn} />
					{/each}
				{/if}

				{#if result.summaries.length > 0}
					<div class="list-stack">
						{#each result.summaries as item (item.file_path)}
							<details class="summary-item">
								<summary class="summary-header">
									<span class="summary-file">{item.file_path}</span>
									<Badge label={item.language} variant="info" />
									{#if !item.success}
										<Badge label={t('summary.itemFailed')} variant="danger" />
									{/if}
								</summary>
								<div class="summary-body">
									{#if !item.success && item.error}
										<InlineError
											message={t('summary.errorPrefix', {
												message: item.error ?? '',
											})}
										/>
									{:else}
										<p class="summary-text">{item.summary}</p>
										<div class="summary-meta">
											<span
												>{t('summary.entities', {
													count: item.entity_count,
												})}</span
											>
											<span
												>{t('summary.lines', { count: item.line_count })}</span
											>
											{#if item.tags.length > 0}
												<span
													>{t('summary.tags', {
														tags: item.tags.join(', '),
													})}</span
												>
											{/if}
											<span
												>{t('summary.importance', {
													level: item.importance_level,
												})}</span
											>
										</div>
										{#if item.main_entities.length > 0}
											<div class="summary-entities">
												<h4 class="mono-label">{t('summary.entitiesTitle')}</h4>
												<ul>
													{#each item.main_entities as entity (entity)}
														<li>{entity}</li>
													{/each}
												</ul>
											</div>
										{/if}
										{#if item.imports.length > 0}
											<div class="summary-entities">
												<h4 class="mono-label">{t('summary.importsTitle')}</h4>
												<ul>
													{#each item.imports.slice(0, 20) as imp (imp)}
														<li>{imp}</li>
													{/each}
													{#if item.imports.length > 20}
														<li class="more">
															{t('summary.moreImports', {
																count: item.imports.length - 20,
															})}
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
	</PageShell>

<style>
	.input-group {
		margin-bottom: var(--space-md);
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
</style>
