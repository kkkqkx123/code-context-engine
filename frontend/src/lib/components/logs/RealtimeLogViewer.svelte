<script lang="ts">
	import { onDestroy, onMount } from 'svelte';
	import { t } from '$lib/i18n/locale.svelte';
	import { wsLogsUrl, type LogEntry } from '$lib/api/logs';
	import Button from '$lib/components/ui/Button.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';
	import EmptyState from '$lib/components/ui/EmptyState.svelte';
	import InlineError from '$lib/components/ui/InlineError.svelte';
	import {
		createAppError,
		type AppError,
	} from '$lib/utils/errors';

	let entries = $state<LogEntry[]>([]);
	let socketError = $state<AppError | null>(null);
	let paused = $state(false);
	let connected = $state(false);
	let levelFilter = $state<string[]>([
		'TRACE',
		'DEBUG',
		'INFO',
		'WARN',
		'ERROR',
	]);
	let keyword = $state('');
	let moduleFilter = $state('');
	let socket: WebSocket | null = null;

	type LevelVariant = 'default' | 'info' | 'success' | 'warning' | 'danger';

	function levelVariant(level: string): LevelVariant {
		switch (level) {
			case 'ERROR':
				return 'danger';
			case 'WARN':
				return 'warning';
			case 'INFO':
				return 'info';
			case 'DEBUG':
				return 'default';
			default:
				return 'inactive' as unknown as LevelVariant;
		}
	}

	function append(entry: LogEntry) {
		if (paused) return;
		if (!levelFilter.includes(entry.level)) return;
		if (moduleFilter && !entry.target.includes(moduleFilter)) return;
		if (
			keyword &&
			!entry.message.includes(keyword) &&
			!entry.target.includes(keyword)
		)
			return;
		entries = [...entries.slice(-499), entry];
	}

	onMount(() => {
		socket = new WebSocket(wsLogsUrl());
		socket.onopen = () => {
			connected = true;
			socketError = null;
		};
		socket.onerror = () => {
			socketError = createAppError(
				'NETWORK',
				t('logs.connectionFailed'),
			);
		};
		socket.onclose = () => (connected = false);
		socket.onmessage = (ev) => {
			try {
				const data = JSON.parse(ev.data) as LogEntry;
				append(data);
			} catch {
				// ignore
			}
		};
	});

	onDestroy(() => {
		socket?.close();
	});

	function toggleLevel(level: string) {
		if (levelFilter.includes(level)) {
			levelFilter = levelFilter.filter((l) => l !== level);
		} else {
			levelFilter = [...levelFilter, level];
		}
	}

	function clear() {
		entries = [];
	}
</script>

<div class="realtime">
	<div class="realtime-toolbar">
		<Badge
			label={connected ? t('health.connected') : t('logs.disconnected')}
			variant={connected ? 'success' : 'danger'}
		/>
		<div class="level-filters" role="group" aria-label={t('logs.levelFilter')}>
			{#each ['TRACE', 'DEBUG', 'INFO', 'WARN', 'ERROR'] as level (level)}
				<Button
					variant="tab"
					size="xs"
					active={levelFilter.includes(level)}
					onclick={() => toggleLevel(level)}
				>
					{level}
				</Button>
			{/each}
		</div>
		<input
			class="text-input text-input--inline"
			placeholder={t('logs.modulePlaceholder')}
			bind:value={moduleFilter}
			aria-label={t('logs.moduleFilter')}
		/>
		<input
			class="text-input text-input--inline"
			placeholder={t('logs.keywordPlaceholder')}
			bind:value={keyword}
			aria-label={t('logs.keywordFilter')}
		/>
		<Button variant="secondary" size="xs" onclick={clear}
			>{t('logs.clear')}</Button
		>
		<Button variant="secondary" size="xs" onclick={() => (paused = !paused)}>
			{paused ? t('logs.resume') : t('logs.pause')}
		</Button>
	</div>
	{#if socketError}
		<InlineError message={socketError.message} code={socketError.code} />
	{/if}
	<div class="realtime-log surface" role="log" aria-live="polite">
		{#if entries.length === 0}
			<EmptyState message={paused ? t('logs.paused') : t('logs.waiting')} />
		{:else}
			{#each entries as e, i (i)}
				<div class="log-line">
					<span class="log-time">[{e.timestamp}]</span>
					<Badge label={e.level} variant={levelVariant(e.level)} />
					<span class="log-target">{e.target}</span>
					<span class="log-message">{e.message}</span>
				</div>
			{/each}
		{/if}
	</div>
</div>

<style>
	.realtime {
		display: flex;
		flex-direction: column;
		gap: var(--space-md);
		height: 100%;
	}

	.realtime-toolbar {
		display: flex;
		align-items: center;
		gap: var(--space-sm);
		flex-wrap: wrap;
		padding-bottom: var(--space-md);
		border-bottom: var(--border-strong);
	}

	.level-filters {
		display: flex;
		border: var(--border-soft);
		width: fit-content;
	}

	.realtime-log {
		background: var(--black);
		color: var(--white);
		font-family: var(--font-mono);
		font-size: var(--text-md);
		line-height: var(--leading-relaxed);
		padding: var(--space-md);
		height: 480px;
		overflow-y: auto;
		display: flex;
		flex-direction: column;
		gap: var(--space-2xs);
	}

	.log-line {
		display: flex;
		align-items: baseline;
		gap: var(--space-xs);
		padding: 0.2rem 0;
		border-bottom: var(--border-chrome-soft);
		min-width: 0;
	}

	.log-line:last-child {
		border-bottom: none;
	}

	.log-time {
		color: var(--gray-500);
		flex-shrink: 0;
	}

	.log-target {
		color: var(--gray-300);
		flex-shrink: 0;
		max-width: 280px;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.log-message {
		color: var(--white);
		flex: 1;
		min-width: 0;
		word-break: break-word;
	}
</style>
