<script lang="ts">
	import type { Snippet } from 'svelte';
	import Icon from '$lib/components/ui/Icon.svelte';
	import { t } from '$lib/i18n/locale.svelte';

	interface Props {
		message?: string;
		/** Stable backend/transport error code shown alongside the message. */
		code?: string | null;
		/** Optional remediation hint reported by the backend. */
		hint?: string | null;
		dismissable?: boolean;
		onDismiss?: () => void;
		onRetry?: () => void;
		children?: Snippet;
	}

	let {
		message = '',
		code = null,
		hint = null,
		dismissable = false,
		onDismiss,
		onRetry,
		children,
	}: Props = $props();

	let showClose = $derived(dismissable || onDismiss !== undefined);
</script>

<div class="error-banner surface" role="alert" aria-atomic="true">
	<div class="error-banner-content">
		{#if code}
			<span class="error-banner-code mono-label">{code}</span>
		{/if}
		{#if message}
			<span>{message}</span>
		{:else}
			{@render children?.()}
		{/if}
		{#if hint}
			<span class="error-banner-hint">{hint}</span>
		{/if}
	</div>
	{#if onRetry || showClose}
		<div class="error-banner-actions">
			{#if onRetry}
				<button
					type="button"
					class="error-banner-retry"
					onclick={() => onRetry?.()}
				>
					{t('common.retry')}
				</button>
			{/if}
			{#if showClose}
				<button
					type="button"
					class="error-banner-dismiss"
					onclick={() => onDismiss?.()}
					aria-label={t('common.dismissError')}
				>
					<Icon name="close" />
				</button>
			{/if}
		</div>
	{/if}
</div>

<style>
	.error-banner {
		display: flex;
		justify-content: space-between;
		align-items: center;
		gap: var(--space-md);
		background: var(--danger);
		color: var(--white);
		padding: var(--space-md);
		margin-bottom: var(--space-lg);
		font-family: var(--font-mono);
		font-size: var(--text-code);
	}

	.error-banner :global(button),
	.error-banner-dismiss {
		background: none;
		border: none;
		color: var(--white);
		cursor: pointer;
		font-size: var(--text-body);
		line-height: 1;
		flex-shrink: 0;
	}

	.error-banner-dismiss:hover {
		opacity: 0.8;
	}

	.error-banner-actions {
		display: flex;
		align-items: center;
		gap: var(--space-xs);
	}

	.error-banner .error-banner-retry {
		border: 1px solid var(--white);
		padding: 0.2rem var(--space-xs);
		font-family: var(--font-mono);
		font-size: var(--text-xs);
	}

	.error-banner .error-banner-retry:hover {
		opacity: 0.8;
	}

	.error-banner-content {
		min-width: 0;
		flex: 1;
		display: flex;
		flex-wrap: wrap;
		align-items: baseline;
		gap: var(--space-xs);
	}

	.error-banner-code {
		font-size: var(--text-sm);
		border: 1px solid var(--white);
		padding: 0 var(--space-2xs);
	}

	.error-banner-hint {
		flex-basis: 100%;
		font-family: var(--font-sans);
		font-size: var(--text-sm);
		opacity: 0.9;
	}
</style>
