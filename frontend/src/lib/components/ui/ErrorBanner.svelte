<script lang="ts">
	import type { Snippet } from 'svelte';
	import Icon from '$lib/components/ui/Icon.svelte';
	import { t } from '$lib/i18n/locale.svelte';

	interface Props {
		message?: string;
		/** Stable backend/transport error code shown alongside the message. */
		code?: string | null;
		dismissable?: boolean;
		onDismiss?: () => void;
		children?: Snippet;
	}

	let {
		message = '',
		code = null,
		dismissable = false,
		onDismiss,
		children,
	}: Props = $props();

	let showClose = $derived(dismissable || onDismiss !== undefined);
</script>

<div class="error-banner surface">
	<div class="error-banner-content">
		{#if code}
			<span class="error-banner-code mono-label">{code}</span>
		{/if}
		{#if message}
			<span>{message}</span>
		{:else}
			{@render children?.()}
		{/if}
	</div>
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
</style>
