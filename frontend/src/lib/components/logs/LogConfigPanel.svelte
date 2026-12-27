<script lang="ts">
	import { onMount } from 'svelte';
	import { t } from '$lib/i18n/locale.svelte';
	import { logsApi, type LogConfig } from '$lib/api/logs';
	import Button from '$lib/components/ui/Button.svelte';
	import Card from '$lib/components/ui/Card.svelte';
	import DescriptionList, {
		type DescriptionItem,
	} from '$lib/components/ui/DescriptionList.svelte';
	import Input from '$lib/components/ui/Input.svelte';
	import InlineError from '$lib/components/ui/InlineError.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';
	import { toAppError, type AppError } from '$lib/utils/errors';

	let config = $state<LogConfig | null>(null);
	let level = $state('info');
	let format = $state('pretty');
	let filter = $state('');
	let saving = $state(false);
	let error = $state<AppError | null>(null);
	let message = $state<string | null>(null);

	let configItems = $derived<DescriptionItem[]>(
		config
			? [
					{ term: t('logs.termOutput'), value: config.output, mono: true },
					{ term: t('logs.termFile'), value: config.file ?? '-', mono: true },
					{
						term: t('logs.termMaxSize'),
						value: String(config.max_file_size_mb ?? '-'),
						mono: true,
					},
					{
						term: t('logs.termMaxFiles'),
						value: String(config.max_files ?? '-'),
						mono: true,
					},
					{
						term: t('logs.termMaxTotal'),
						value: String(config.max_total_size_mb ?? '-'),
						mono: true,
					},
					{
						term: t('logs.termWsCapacity'),
						value: String(config.ws_capacity),
						mono: true,
					},
					{
						term: t('logs.termBuffer'),
						value: String(config.memory_buffer_size),
						mono: true,
					},
				]
			: [],
	);

	async function load() {
		try {
			config = await logsApi.getConfig();
			level = config.level;
			format = config.format;
			filter = config.filter ?? '';
		} catch (e) {
			error = toAppError(e, t('logs.loadFailed'));
		}
	}

	async function save() {
		saving = true;
		error = null;
		message = null;
		try {
			await logsApi.updateConfig({
				level,
				format,
				filter: filter || undefined,
			});
			message = t('logs.configUpdated');
			await load();
		} catch (e) {
			error = toAppError(e, t('logs.saveFailed'));
		} finally {
			saving = false;
		}
	}

	onMount(load);
</script>

{#if config}
	<Card
		title={t('logs.currentConfig')}
		subtitle={t('logs.currentConfigSubtitle')}
	>
		<DescriptionList label={t('logs.currentConfigLabel')} items={configItems} />
	</Card>
{/if}

<Card title={t('logs.updateLogging')} subtitle={t('logs.updateSubtitle')}>
	{#if error}
		<InlineError
			message={error.message}
			code={error.code}
			hint={error.hint}
		/>
	{/if}
	{#if message}
		<div class="success-note">
			<Badge label={t('logs.updated')} variant="success" />
			<span>{message}</span>
		</div>
	{/if}
	<div class="form-grid">
		<label class="form-field" for="log-level">
			<span class="form-label">{t('logs.level')}</span>
			<select id="log-level" class="text-input" bind:value={level}>
				<option value="trace">trace</option>
				<option value="debug">debug</option>
				<option value="info">info</option>
				<option value="warn">warn</option>
				<option value="error">error</option>
			</select>
		</label>
		<label class="form-field" for="log-format">
			<span class="form-label">{t('logs.format')}</span>
			<select id="log-format" class="text-input" bind:value={format}>
				<option value="pretty">pretty</option>
				<option value="compact">compact</option>
				<option value="json">json</option>
			</select>
		</label>
	</div>
	<div class="full-row">
		<Input
			id="log-filter"
			label={t('logs.filterDirectives')}
			bind:value={filter}
			placeholder={t('logs.filterPlaceholder')}
		/>
	</div>
	<div class="reload-actions">
		<Button onclick={save} disabled={saving}>
			{saving ? t('logs.saving') : t('logs.save')}
		</Button>
	</div>
</Card>

<style>
	.success-note {
		display: flex;
		align-items: center;
		gap: var(--space-sm);
		margin-bottom: var(--space-md);
		font-size: var(--text-code);
	}

	.full-row {
		margin-bottom: var(--space-md);
	}
</style>
