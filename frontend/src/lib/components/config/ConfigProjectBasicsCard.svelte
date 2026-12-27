<script lang="ts">
	/**
	 * Project basics form card for the config page: identity and file
	 * filters stored in the project registry. All form state is bound from
	 * the page so unsaved edits survive tab switches; the page owns load
	 * and save.
	 */
	import Card from '$lib/components/ui/Card.svelte';
	import { t } from '$lib/i18n/locale.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import InlineError from '$lib/components/ui/InlineError.svelte';
	import { fieldErrorFor, type AppError } from '$lib/utils/errors';
	import Badge from '$lib/components/ui/Badge.svelte';
	import Input from '$lib/components/ui/Input.svelte';
	import Toggle from '$lib/components/ui/Toggle.svelte';

	interface Props {
		rootPath?: string;
		basicName?: string;
		basicExtensions?: string;
		basicExcludeDirs?: string;
		basicIgnorePatterns?: string;
		basicRespectGitignore?: boolean;
		basicLoaded?: boolean;
		basicLoading?: boolean;
		basicSaving?: boolean;
		basicError?: AppError | null;
		basicResult?: string | null;
		onSave: () => void;
	}

	let {
		rootPath = '',
		basicName = $bindable(''),
		basicExtensions = $bindable(''),
		basicExcludeDirs = $bindable(''),
		basicIgnorePatterns = $bindable(''),
		basicRespectGitignore = $bindable(true),
		basicLoaded = false,
		basicLoading = false,
		basicSaving = false,
		basicError = null,
		basicResult = null,
		onSave,
	}: Props = $props();

	const MAPPED_FIELDS = [
		'name',
		'extensions',
		'exclude_dirs',
		'ignore_patterns',
	];

	let basicErrorMapped = $derived(
		basicError?.field != null && MAPPED_FIELDS.includes(basicError.field),
	);
</script>

<Card title={t('config.basicsTitle')} subtitle={t('config.basicsSubtitle')}>
	{#if basicLoading && !basicLoaded}
		<p class="empty-hint">{t('config.loadingProject')}</p>
	{:else}
		<p class="reload-description">
			Root path is managed at creation time and cannot be changed here:
			<code>{rootPath || '—'}</code>
		</p>
		<div class="form-grid">
			<label class="form-field">
				<span class="form-label">{t('config.nameLabel')}</span>
				<Input
					bind:value={basicName}
					placeholder={t('config.namePlaceholder')}
					error={fieldErrorFor(basicError, 'name')}
				/>
			</label>
			<label class="form-field">
				<span class="form-label">{t('config.extsLabel')}</span>
				<Input
					bind:value={basicExtensions}
					placeholder={t('config.extsPlaceholder')}
					error={fieldErrorFor(basicError, 'extensions')}
				/>
			</label>
			<label class="form-field">
				<span class="form-label">{t('config.excludeLabel')}</span>
				<Input
					bind:value={basicExcludeDirs}
					placeholder={t('config.excludePlaceholder')}
					error={fieldErrorFor(basicError, 'exclude_dirs')}
				/>
			</label>
			<label class="form-field">
				<span class="form-label">{t('config.ignoreLabel')}</span>
				<Input
					bind:value={basicIgnorePatterns}
					placeholder={t('config.ignorePlaceholder')}
					error={fieldErrorFor(basicError, 'ignore_patterns')}
				/>
			</label>
		</div>
		<div class="toggle-row">
			<Toggle
				checked={basicRespectGitignore}
				label={t('config.gitignore')}
				onchange={(e) => (basicRespectGitignore = e.checked)}
			/>
		</div>

		<div class="reload-actions">
			<Button onclick={onSave} disabled={basicSaving || basicLoading}>
				{#if basicSaving}{t('config.saving')}{:else}{t(
						'config.saveBasics',
					)}{/if}
			</Button>
		</div>

		{#if basicError && !basicErrorMapped}
			<InlineError
				message={basicError.message}
				code={basicError.code}
				hint={basicError.hint}
			/>
		{/if}
		{#if basicResult}
			<div class="reload-result">
				<Badge label={t('config.saved')} variant="active" />
				<span class="reload-message">{basicResult}</span>
			</div>
		{/if}
	{/if}
</Card>

<style>
	.toggle-row {
		margin: var(--space-xs) 0 var(--space-md);
	}
</style>
