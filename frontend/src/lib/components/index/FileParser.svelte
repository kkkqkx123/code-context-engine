<script lang="ts">
	import {
		createAppError,
		toAppError,
		type AppError,
	} from '$lib/utils/errors';
	import { t } from '$lib/i18n/locale.svelte';
	import { indexApi, type ParseResult } from '$lib/api/index';
	import Card from '../ui/Card.svelte';
	import Button from '../ui/Button.svelte';
	import Input from '../ui/Input.svelte';
	import CodeBlock from '../ui/CodeBlock.svelte';
	import Badge from '../ui/Badge.svelte';
	import InlineError from '../ui/InlineError.svelte';

	let filePath = $state('');
	let isLoading = $state(false);
	let parseResult = $state<ParseResult | null>(null);
	let error = $state<AppError | null>(null);

	async function handleParse() {
		if (!filePath) {
			error = createAppError(
				'INVALID_INPUT',
				t('index.filePathRequired'),
			);
			return;
		}

		isLoading = true;
		error = null;
		parseResult = null;

		try {
			const result = await indexApi.parseFile(filePath);
			parseResult = result;
		} catch (err) {
			error = toAppError(err, t('index.parseFailed'));
		} finally {
			isLoading = false;
		}
	}

	function resetForm() {
		filePath = '';
		parseResult = null;
		error = null;
	}
</script>

<Card title={t('index.parserTitle')} subtitle={t('index.parserSubtitle')}>
	<div class="parser-section">
		<form
			onsubmit={(e) => {
				e.preventDefault();
				handleParse();
			}}
		>
			<Input
				label={t('index.filePath')}
				type="text"
				bind:value={filePath}
				required={true}
				placeholder={t('index.parserPlaceholder')}
			/>

			<div class="form-actions">
				<Button type="submit" variant="primary" disabled={isLoading}>
					{#if isLoading}
						{t('index.parsing')}
					{:else}
						{t('index.parseFile')}
					{/if}
				</Button>
				<Button type="button" variant="secondary" onclick={resetForm}>
					{t('index.clear')}
				</Button>
			</div>
		</form>
	</div>

	{#if error}
		<InlineError
			message={error.message}
			code={error.code}
			hint={error.hint}
		/>
	{/if}

	{#if parseResult}
		<div class="results-section">
			<div class="result-header">
				<h3>{t('index.parseResults')}</h3>
				<div class="tool-form-row">
					<Badge variant="active">{parseResult.language}</Badge>
					<span class="entity-count mono-label"
						>{t('index.entitiesFound', {
							count: parseResult.entities.length,
						})}</span
					>
				</div>
			</div>

			<div class="file-info">
				<span class="form-label">{t('index.fileTerm')}</span>
				<span class="info-value">{parseResult.file_path}</span>
			</div>

			<div class="entities-list">
				<h4>{t('index.extracted')}</h4>
				{#if parseResult.entities.length === 0}
					<p class="empty-hint empty-hint--compact">
						{t('index.noEntities')}
					</p>
				{:else}
					{#each parseResult.entities as entity (entity.id || entity.name)}
						<div class="entity-item surface">
							<div class="entity-header">
								<span class="entity-type mono-label"
									>{entity.kind || t('index.unknown')}</span
								>
								<span class="entity-name"
									>{entity.name || t('index.unnamed')}</span
								>
							</div>
							{#if entity.signature}
								<p class="entity-description">
									{entity.signature}
								</p>
							{/if}
							{#if entity.start_line != null}
								<div class="entity-location">
									<span class="location-label">{t('index.location')}</span>
									<span class="location-value">
										{t('index.lineRange', {
											start: entity.start_line,
											end: entity.end_line ?? '',
										})}
									</span>
								</div>
							{/if}
						</div>
					{/each}
				{/if}
			</div>

			{#if parseResult.entities.length > 0}
				<div class="raw-data">
					<h4>{t('index.rawJson')}</h4>
					<CodeBlock
						language="json"
						code={JSON.stringify(parseResult.entities, null, 2)}
					/>
				</div>
			{/if}
		</div>
	{/if}
</Card>

<style>
	.parser-section {
		margin-bottom: var(--space-xl);
	}

	form {
		display: flex;
		flex-direction: column;
		gap: var(--space-lg);
	}

	.form-actions {
		display: flex;
		gap: var(--space-md);
	}

	.results-section {
		border-top: var(--border-muted);
		padding-top: var(--space-xl);
	}

	.result-header {
		display: flex;
		justify-content: space-between;
		align-items: center;
		margin-bottom: var(--space-lg);
	}

	.result-header h3 {
		font-size: var(--text-title);
		margin: 0;
	}

	.entity-count {
		font-size: var(--text-md);
		color: var(--gray-600);
	}

	.file-info {
		padding: var(--space-md);
		background: var(--gray-100);
		border: var(--border-muted);
		margin-bottom: var(--space-xl);
	}

	.info-value {
		font-family: var(--font-mono);
		font-size: var(--text-code);
	}

	.entities-list {
		margin-bottom: var(--space-xl);
	}

	.entities-list h4 {
		font-size: var(--text-body);
		margin-bottom: var(--space-md);
		text-transform: uppercase;
		letter-spacing: var(--tracking-wide);
	}

	.entity-item {
		padding: var(--space-card);
		margin-bottom: var(--space-md);
		transition: background-color var(--duration-fast);
	}

	.entity-item:hover {
		background: var(--gray-100);
	}

	.entity-header {
		display: flex;
		gap: var(--space-md);
		align-items: center;
		margin-bottom: var(--space-sm);
	}

	.entity-type {
		font-size: var(--text-sm);
		padding: var(--space-2xs) var(--space-xs);
		background: var(--black);
		color: var(--white);
	}

	.entity-name {
		font-family: var(--font-sans);
		font-weight: 700;
		font-size: var(--text-body);
	}

	.entity-description {
		font-size: var(--text-body);
		color: var(--gray-600);
		line-height: var(--leading-relaxed);
		margin-bottom: var(--space-sm);
	}

	.entity-location {
		font-family: var(--font-mono);
		font-size: var(--text-md);
		color: var(--gray-600);
	}

	.location-label {
		text-transform: uppercase;
		letter-spacing: var(--tracking-wide);
		margin-right: var(--space-xs);
	}

	.raw-data {
		margin-top: var(--space-xl);
	}

	.raw-data h4 {
		font-size: var(--text-body);
		margin-bottom: var(--space-md);
		text-transform: uppercase;
		letter-spacing: var(--tracking-wide);
	}
</style>
