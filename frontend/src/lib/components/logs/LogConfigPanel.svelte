<script lang="ts">
	import { onMount } from 'svelte';
	import { logsApi, type LogConfig } from '$lib/api/logs';
	import Button from '$lib/components/ui/Button.svelte';
	import Card from '$lib/components/ui/Card.svelte';
	import DescriptionList, {
		type DescriptionItem,
	} from '$lib/components/ui/DescriptionList.svelte';
	import Input from '$lib/components/ui/Input.svelte';
	import InlineError from '$lib/components/ui/InlineError.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';

	let config = $state<LogConfig | null>(null);
	let level = $state('info');
	let format = $state('pretty');
	let filter = $state('');
	let saving = $state(false);
	let error = $state<string | null>(null);
	let message = $state<string | null>(null);

	let configItems = $derived<DescriptionItem[]>(
		config
			? [
					{ term: 'Output', value: config.output, mono: true },
					{ term: 'File', value: config.file ?? '-', mono: true },
					{
						term: 'Max file size (MB)',
						value: String(config.max_file_size_mb ?? '-'),
						mono: true,
					},
					{
						term: 'Max files',
						value: String(config.max_files ?? '-'),
						mono: true,
					},
					{
						term: 'Max total size (MB)',
						value: String(config.max_total_size_mb ?? '-'),
						mono: true,
					},
					{
						term: 'WS capacity',
						value: String(config.ws_capacity),
						mono: true,
					},
					{
						term: 'Buffer size',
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
			error = e instanceof Error ? e.message : String(e);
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
			message = 'Configuration updated';
			await load();
		} catch (e) {
			error = e instanceof Error ? e.message : String(e);
		} finally {
			saving = false;
		}
	}

	onMount(load);
</script>

{#if config}
	<Card title="Current Configuration" subtitle="Read-only runtime values">
		<DescriptionList
			label="Current logging configuration"
			items={configItems}
		/>
	</Card>
{/if}

<Card title="Update Logging" subtitle="Level, format and filter directives">
	{#if error}
		<InlineError message={error} />
	{/if}
	{#if message}
		<div class="success-note">
			<Badge label="Updated" variant="success" />
			<span>{message}</span>
		</div>
	{/if}
	<div class="form-grid">
		<label class="form-field" for="log-level">
			<span class="form-label">Level</span>
			<select id="log-level" class="text-input" bind:value={level}>
				<option value="trace">trace</option>
				<option value="debug">debug</option>
				<option value="info">info</option>
				<option value="warn">warn</option>
				<option value="error">error</option>
			</select>
		</label>
		<label class="form-field" for="log-format">
			<span class="form-label">Format</span>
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
			label="Filter directives"
			bind:value={filter}
			placeholder="info,cce_server=debug"
		/>
	</div>
	<div class="reload-actions">
		<Button onclick={save} disabled={saving}>
			{saving ? 'Saving...' : 'Save'}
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
