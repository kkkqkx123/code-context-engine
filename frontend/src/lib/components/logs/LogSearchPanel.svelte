<script lang="ts">
	import { onMount } from 'svelte';
	import { t } from '$lib/i18n/locale.svelte';
	import { logsApi, type LogEntry } from '$lib/api/logs';
	import Button from '$lib/components/ui/Button.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';
	import Card from '$lib/components/ui/Card.svelte';
	import Toolbar from '$lib/components/ui/Toolbar.svelte';
	import InlineError from '$lib/components/ui/InlineError.svelte';
	import ListShell from '$lib/components/ui/ListShell.svelte';
	import { toAppError, type AppError } from '$lib/utils/errors';

	let entries = $state<LogEntry[]>([]);
	let total = $state(0);
	let level = $state('');
	let module = $state('');
	let query = $state('');
	let startTime = $state('');
	let endTime = $state('');
	let page = $state(1);
	let pageSize = $state(100);
	let loading = $state(false);
	let error = $state<AppError | null>(null);

	async function search() {
		loading = true;
		error = null;
		try {
			const res = await logsApi.getLogs({
				level: level || undefined,
				module: module || undefined,
				query: query || undefined,
				start_time: startTime || undefined,
				end_time: endTime || undefined,
				page,
				page_size: pageSize,
			});
			entries = res.entries;
			total = res.total;
		} catch (e) {
			error = toAppError(e, t('logs.loadFailed'));
		} finally {
			loading = false;
		}
	}

	function prevPage() {
		if (page > 1) {
			page--;
			search();
		}
	}

	function nextPage() {
		page++;
		search();
	}

	onMount(search);

	function exportCsv() {
		const rows = ['timestamp,level,target,message'];
		for (const e of entries) {
			rows.push(
				`"${e.timestamp}","${e.level}","${e.target}","${e.message.replace(/"/g, '""')}"`,
			);
		}
		const blob = new Blob([rows.join('\n')], { type: 'text/csv' });
		const url = URL.createObjectURL(blob);
		const a = document.createElement('a');
		a.href = url;
		a.download = 'logs.csv';
		a.click();
		URL.revokeObjectURL(url);
	}

	type LevelVariant = 'default' | 'info' | 'success' | 'warning' | 'danger';

	function levelVariant(raw: string): LevelVariant {
		switch (raw) {
			case 'ERROR':
				return 'danger';
			case 'WARN':
				return 'warning';
			case 'INFO':
				return 'info';
			default:
				return 'default';
		}
	}
</script>

<Card
	title={t('logs.searchFilters')}
	subtitle={t('logs.searchFiltersSubtitle')}
>
	<div class="form-grid">
		<label class="form-field">
			<span class="form-label">{t('logs.logLevel')}</span>
			<select
				class="select"
				bind:value={level}
				aria-label={t('logs.logLevelLabel')}
			>
				<option value="">{t('logs.allLevels')}</option>
				<option value="TRACE">TRACE</option>
				<option value="DEBUG">DEBUG</option>
				<option value="INFO">INFO</option>
				<option value="WARN">WARN</option>
				<option value="ERROR">ERROR</option>
			</select>
		</label>
		<label class="form-field">
			<span class="form-label">{t('logs.module')}</span>
			<input
				class="text-input"
				placeholder={t('logs.modulePh')}
				bind:value={module}
			/>
		</label>
		<label class="form-field">
			<span class="form-label">{t('logs.keyword')}</span>
			<input
				class="text-input"
				placeholder={t('logs.keywordPh')}
				bind:value={query}
			/>
		</label>
		<label class="form-field">
			<span class="form-label">{t('logs.startTime')}</span>
			<input
				class="text-input"
				placeholder={t('logs.startPh')}
				bind:value={startTime}
			/>
		</label>
		<label class="form-field">
			<span class="form-label">{t('logs.endTime')}</span>
			<input
				class="text-input"
				placeholder={t('logs.endPh')}
				bind:value={endTime}
			/>
		</label>
		<label class="form-field">
			<span class="form-label">{t('logs.pageSize')}</span>
			<input class="text-input" type="number" bind:value={pageSize} />
		</label>
	</div>
	{#if error}
		<InlineError
			message={error.message}
			code={error.code}
			hint={error.hint}
		/>
	{/if}
	<Toolbar>
		<span class="list-count">{t('logs.total', { total })}</span>
		{#snippet actions()}
			<Button variant="secondary" onclick={exportCsv}
				>{t('logs.exportCsv')}</Button
			>
			<Button onclick={() => search()} disabled={loading}>
				{loading ? t('logs.searching') : t('logs.search')}
			</Button>
		{/snippet}
	</Toolbar>
</Card>

<Card
	title={t('logs.results')}
	subtitle={t('logs.resultsSubtitle', { count: entries.length, page })}
>
	<ListShell
		{loading}
		loadingMessage={t('logs.searchingLogs')}
		empty={entries.length === 0}
		emptyMessage={t('logs.noMatch')}
		paging={{
			mode: 'offset',
			page,
			total: Math.max(1, Math.ceil(total / pageSize)),
			onPrev: prevPage,
			onNext: nextPage,
			prevLabel: t('common.previous'),
			nextLabel: t('common.next'),
			size: 'xs',
			prevDisabled: page <= 1,
			nextDisabled: entries.length < pageSize,
		}}
	>
		<div class="table-wrap">
			<table class="table">
				<thead>
					<tr>
						<th>{t('logs.colTime')}</th>
						<th>{t('logs.colLevel')}</th>
						<th>{t('logs.colTarget')}</th>
						<th>{t('logs.colMessage')}</th>
					</tr>
				</thead>
				<tbody>
					{#each entries as e, i (i)}
						<tr>
							<td class="font-mono">{e.timestamp}</td>
							<td><Badge label={e.level} variant={levelVariant(e.level)} /></td>
							<td class="font-mono">{e.target}</td>
							<td>{e.message}</td>
						</tr>
					{/each}
				</tbody>
			</table>
		</div>
	</ListShell>
</Card>
