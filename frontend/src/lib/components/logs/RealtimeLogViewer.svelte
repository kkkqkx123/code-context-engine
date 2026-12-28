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
		ERROR_CODES,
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
	let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
	let reconnectAttempt = 0;
	let disposed = false;

	const MAX_RECONNECT_DELAY_MS = 30_000;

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

	function setSocketError(code: string, messageKey: string) {
		const next = createAppError(code, t(messageKey));
		if (
			!socketError ||
			socketError.code !== next.code ||
			socketError.message !== next.message
		) {
			socketError = next;
		}
	}

	function clearReconnectTimer() {
		if (reconnectTimer !== null) {
			clearTimeout(reconnectTimer);
			reconnectTimer = null;
		}
	}

	function closeSocket() {
		const current = socket;
		socket = null;
		if (!current) return;
		current.onopen = null;
		current.onerror = null;
		current.onclose = null;
		current.onmessage = null;
		current.close();
	}

	function scheduleReconnect() {
		if (disposed || reconnectTimer !== null) return;
		const delay = Math.min(
			1000 * 2 ** reconnectAttempt,
			MAX_RECONNECT_DELAY_MS,
		);
		reconnectAttempt += 1;
		reconnectTimer = setTimeout(() => {
			reconnectTimer = null;
			connect();
		}, delay);
	}

	function connect() {
		if (disposed) return;
		clearReconnectTimer();
		closeSocket();
		connected = false;

		let current: WebSocket | null = null;
		try {
			current = new WebSocket(wsLogsUrl());
		} catch {
			setSocketError(ERROR_CODES.NETWORK, 'logs.connectionFailed');
			scheduleReconnect();
			return;
		}
		if (!current) return;
		socket = current;
		current.onopen = () => {
			if (disposed || socket !== current) return;
			connected = true;
			reconnectAttempt = 0;
			socketError = null;
		};
		current.onerror = () => {
			if (disposed || socket !== current) return;
			setSocketError(ERROR_CODES.NETWORK, 'logs.connectionFailed');
		};
		current.onclose = () => {
			if (disposed || socket !== current) return;
			connected = false;
			if (!socketError) {
				setSocketError(ERROR_CODES.NETWORK, 'logs.connectionLost');
			}
			scheduleReconnect();
		};
		current.onmessage = (ev) => {
			try {
				const data = JSON.parse(ev.data) as LogEntry;
				append(data);
			} catch {
				// Malformed frames are ignored; the stream keeps running.
			}
		};
	}

	function retryNow() {
		clearReconnectTimer();
		reconnectAttempt = 0;
		socketError = null;
		connect();
	}

	onMount(() => {
		disposed = false;
		connect();
	});

	onDestroy(() => {
		disposed = true;
		clearReconnectTimer();
		closeSocket();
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
		<Button variant="secondary" size="xs" onclick={clear}>
			{t('logs.clear')}
		</Button>
		<Button variant="secondary" size="xs" onclick={() => (paused = !paused)}>
			{paused ? t('logs.resume') : t('logs.pause')}
		</Button>
	</div>
	{#if socketError}
		<div class="realtime-error">
			<InlineError message={socketError.message} code={socketError.code} />
			<Button variant="secondary" size="xs" onclick={retryNow}>
				{t('common.retry')}
			</Button>
		</div>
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

	.realtime-error {
		display: flex;
		align-items: flex-start;
		gap: var(--space-sm);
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
