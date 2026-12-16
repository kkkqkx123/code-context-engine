<script lang="ts">
	/**
	 * Global configuration snapshot card for the config page. Read-only
	 * server state: the page owns loading and refresh.
	 */
	import Card from '$lib/components/ui/Card.svelte';
	import { t } from '$lib/i18n/locale.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';
	import type { ConfigInfoResponse } from '$lib/api/config';

	interface Props {
		configInfo: ConfigInfoResponse | null;
		loading?: boolean;
		onRefresh: () => void;
	}

	let { configInfo, loading = false, onRefresh }: Props = $props();

	function databaseField(name: string): string {
		const db = configInfo?.database as
			Record<string, unknown> | null | undefined;
		const value = db?.[name];
		return typeof value === 'string' && value.trim() ? value : 'unknown';
	}
</script>

<Card title={t('config.globalTitle')} subtitle={t('config.globalSubtitle')}>
	{#if loading && !configInfo}
		<p class="empty-hint">{t('config.loadingConfig')}</p>
	{:else if configInfo}
		<div class="config-grid">
			<div class="config-item">
				<span class="form-label">{t('config.vectorBackend')}</span>
				<span class="config-value">{databaseField('vector_backend')}</span>
			</div>
			<div class="config-item">
				<span class="form-label">{t('config.relationBackend')}</span>
				<span class="config-value">{databaseField('relation_backend')}</span>
			</div>
			<div class="config-item">
				<span class="form-label">{t('config.fulltextBackend')}</span>
				<span class="config-value">{databaseField('fulltext_backend')}</span>
			</div>
			<div class="config-item">
				<span class="form-label">{t('config.initialized')}</span>
				<Badge
					label={configInfo.initialized ? t('config.yes') : t('config.no')}
					variant={configInfo.initialized ? 'active' : 'inactive'}
				/>
			</div>
			<div class="config-item">
				<span class="form-label">{t('config.projects')}</span>
				<span class="config-value">{configInfo.project_count}</span>
			</div>
		</div>

		<p class="reload-description">
			{t('config.backendsNote')}
		</p>

		<div class="config-section">
			<h3 class="section-title">{t('config.database')}</h3>
			<pre class="config-json">{JSON.stringify(
					configInfo.database,
					null,
					2,
				)}</pre>
		</div>

		<div class="config-section">
			<h3 class="section-title">{t('config.embedder')}</h3>
			<pre class="config-json">{JSON.stringify(
					configInfo.embedder,
					null,
					2,
				)}</pre>
		</div>

		<div class="config-section">
			<h3 class="section-title">{t('config.fullSnapshot')}</h3>
			<p class="reload-description">
				{t('config.snapshotDesc')}
			</p>
			<pre class="config-json">{JSON.stringify(
					(configInfo as Record<string, unknown>).config ?? {},
					null,
					2,
				)}</pre>
		</div>

		<div class="reload-actions">
			<Button onclick={onRefresh} disabled={loading}>
				{#if loading}{t('config.refreshing')}{:else}{t(
						'config.refreshSnapshot',
					)}{/if}
			</Button>
		</div>
	{:else}
		<p class="empty-hint">{t('config.noData')}</p>
	{/if}
</Card>

<style>
	.config-grid {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(200px, 1fr));
		gap: var(--space-md);
		margin-bottom: var(--space-lg);
	}

	.config-item {
		display: flex;
		align-items: center;
		gap: var(--space-sm);
		padding: var(--space-sm);
		border: var(--border-muted);
	}

	.config-value {
		font-family: var(--font-mono);
		font-size: var(--text-body);
		font-weight: 700;
	}

	.config-section {
		margin-top: var(--space-lg);
	}

	.config-json {
		background: var(--gray-50);
		border: var(--border-muted);
		padding: var(--space-md);
		font-family: var(--font-mono);
		font-size: var(--text-md);
		overflow-x: auto;
		white-space: pre-wrap;
		line-height: var(--leading-normal);
		max-height: 480px;
		overflow-y: auto;
	}
</style>
