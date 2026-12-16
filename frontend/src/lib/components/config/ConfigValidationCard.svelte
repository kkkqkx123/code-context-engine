<script lang="ts">
	/**
	 * Global validation summary card for the config page: cross-module
	 * check results for the active configuration. The page owns the
	 * validation request.
	 */
	import Card from '$lib/components/ui/Card.svelte';
	import { t } from '$lib/i18n/locale.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';
	import type { ConfigValidateResponse } from '$lib/api/config';

	interface Props {
		validateResult: ConfigValidateResponse | null;
		validating?: boolean;
		onValidate: () => void;
	}

	let { validateResult, validating = false, onValidate }: Props = $props();
</script>

<Card title={t('config.validateTitle')} subtitle={t('config.validateSubtitle')}>
	{#if validateResult}
		<div class="validate-status">
			<span class="validate-label">{t('config.validateStatus')}</span>
			<Badge
				label={validateResult.valid ? t('config.valid') : t('config.invalid')}
				variant={validateResult.valid ? 'active' : 'inactive'}
			/>
			<span style="flex: 1"></span>
			<Button onclick={onValidate} disabled={validating}>
				{#if validating}{t('config.checking')}{:else}{t(
						'config.revalidate',
					)}{/if}
			</Button>
		</div>

		{#if validateResult.errors.length > 0}
			<div class="issue-section">
				<h3 class="section-title">
					{t('config.errors', { count: validateResult.errors.length })}
				</h3>
				<ul class="issue-list">
					{#each validateResult.errors as err (err)}
						<li class="issue-item error">{err}</li>
					{/each}
				</ul>
			</div>
		{/if}

		{#if validateResult.warnings.length > 0}
			<div class="issue-section">
				<h3 class="section-title">
					{t('config.warnings', { count: validateResult.warnings.length })}
				</h3>
				<ul class="issue-list">
					{#each validateResult.warnings as warn (warn)}
						<li class="issue-item warning">{warn}</li>
					{/each}
				</ul>
			</div>
		{/if}

		{#if validateResult.dependency_warnings.length > 0}
			<div class="issue-section">
				<h3 class="section-title">
					{t('config.depWarnings', {
						count: validateResult.dependency_warnings.length,
					})}
				</h3>
				<ul class="issue-list">
					{#each validateResult.dependency_warnings as dw (dw.field)}
						<li class="issue-item warning">
							<strong>{dw.field}:</strong>
							{dw.suggestion}
						</li>
					{/each}
				</ul>
			</div>
		{/if}

		{#if validateResult.valid && validateResult.errors.length === 0 && validateResult.warnings.length === 0 && validateResult.dependency_warnings.length === 0}
			<p class="empty-hint">{t('config.noIssues')}</p>
		{/if}
	{:else}
		<p class="empty-hint">{t('config.loadingValidation')}</p>
	{/if}
</Card>

<style>
	.validate-status {
		display: flex;
		align-items: center;
		gap: var(--space-sm);
		margin-bottom: var(--space-lg);
	}

	.issue-section {
		margin-top: var(--space-lg);
	}

	.issue-list {
		list-style: none;
		padding: 0;
		margin: 0;
		display: flex;
		flex-direction: column;
		gap: var(--space-xs);
	}

	.issue-item {
		padding: var(--space-sm) var(--space-md);
		font-family: var(--font-mono);
		font-size: var(--text-md);
		border: var(--border-muted);
		line-height: var(--leading-normal);
	}

	.issue-item.error {
		border-color: var(--danger);
		color: var(--danger);
		background: var(--danger-bg);
	}

	.issue-item.warning {
		border-color: var(--warning);
		color: var(--warning);
		background: var(--warning-bg);
	}
</style>
