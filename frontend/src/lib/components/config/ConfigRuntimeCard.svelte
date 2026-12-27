<script lang="ts">
	/**
	 * Project runtime config card for the config page: JSON editor over the
	 * merged AppConfig document, with version stamp, reload-from-file and
	 * save actions. Editor state is bound from the page so unsaved edits
	 * survive tab switches; the page owns every request.
	 */
	import Card from '$lib/components/ui/Card.svelte';
	import { t } from '$lib/i18n/locale.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';
	import InlineError from '$lib/components/ui/InlineError.svelte';
	import type { AppError } from '$lib/utils/errors';
	import type { ConfigValidateResponse } from '$lib/api/config';
	import type { ProjectConfigUpdateResponse } from '$lib/api';

	interface Props {
		runtimeText?: string;
		runtimeLoaded?: boolean;
		runtimeLoading?: boolean;
		runtimeSaving?: boolean;
		runtimeError?: AppError | null;
		runtimeResult?: ProjectConfigUpdateResponse | null;
		runtimeVersion?: number | null;
		reloadMessage?: string | null;
		reloading?: boolean;
		validateResult?: ConfigValidateResponse | null;
		validating?: boolean;
		/** Current project id, shown in the version row. */
		projectId?: string | number | null;
		onValidate: () => void;
		onReloadFromFile: () => void;
		onSave: () => void;
	}

	let {
		runtimeText = $bindable(''),
		runtimeLoaded = false,
		runtimeLoading = false,
		runtimeSaving = false,
		runtimeError = null,
		runtimeResult = null,
		runtimeVersion = null,
		reloadMessage = null,
		reloading = false,
		validateResult = null,
		validating = false,
		projectId = null,
		onValidate,
		onReloadFromFile,
		onSave,
	}: Props = $props();
</script>

<Card title={t('config.runtimeTitle')} subtitle={t('config.runtimeSubtitle')}>
	{#if runtimeLoading && !runtimeLoaded}
		<p class="empty-hint">{t('config.loadingRuntime')}</p>
	{:else}
		<div class="version-row">
			<span class="form-label">Project #{projectId}</span>
			{#if runtimeVersion !== null}
				<Badge label={`v${runtimeVersion}`} variant="active" />
			{/if}
			{#if validateResult}
				<Badge
					label={validateResult.valid
						? t('config.globalValid')
						: t('config.globalInvalid')}
					variant={validateResult.valid ? 'active' : 'inactive'}
				/>
			{/if}
			<span style="flex: 1"></span>
			<Button onclick={onValidate} disabled={validating}>
				{#if validating}Checking...{:else}Re-validate{/if}
			</Button>
		</div>
		<textarea
			class="config-editor"
			bind:value={runtimeText}
			spellcheck="false"
			aria-label={t('config.runtimeJson')}></textarea>

		<div class="reload-actions reload-actions--split">
			<Button
				onclick={onReloadFromFile}
				disabled={reloading || runtimeLoading}
				variant="secondary"
			>
				{#if reloading}{t('config.reloading')}{:else}{t(
						'config.reloadFromFile',
					)}{/if}
			</Button>
			<Button onclick={onSave} disabled={runtimeSaving || runtimeLoading}>
				{#if runtimeSaving}{t('config.saving')}{:else}{t(
						'config.saveRuntime',
					)}{/if}
			</Button>
		</div>

		{#if runtimeError}
			<InlineError
				message={runtimeError.message}
				code={runtimeError.code}
				hint={runtimeError.hint}
			/>
		{/if}

		{#if runtimeResult}
			<div class="reload-result">
				<Badge
					label={runtimeResult.success
						? t('config.success')
						: t('config.failed')}
					variant={runtimeResult.success ? 'active' : 'inactive'}
				/>
				<Badge
					label={runtimeResult.hot_reload_applied
						? t('config.hotReload')
						: t('config.restartNeeded')}
					variant={runtimeResult.hot_reload_applied ? 'success' : 'warning'}
				/>
				<span class="reload-message">{runtimeResult.message}</span>
			</div>
		{/if}

		{#if reloadMessage}
			<div class="reload-result">
				<Badge label={t('config.reloaded')} variant="active" />
				<span class="reload-message">{reloadMessage}</span>
			</div>
		{/if}
	{/if}
</Card>

<style>
	.config-editor {
		width: 100%;
		min-height: 320px;
		padding: var(--space-md);
		background: var(--gray-50);
		border: var(--border-soft);
		font-family: var(--font-mono);
		font-size: var(--text-lg);
		line-height: var(--leading-relaxed);
		color: var(--black);
		resize: vertical;
	}

	.config-editor:focus {
		border-color: var(--accent);
	}
</style>
