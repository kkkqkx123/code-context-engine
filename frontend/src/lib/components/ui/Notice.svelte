<script lang="ts">
	import type { Snippet } from 'svelte';
	import type { NoticeVariant } from '$lib/utils/tone';

	interface Props {
		variant?: NoticeVariant;
		message?: string;
		label?: string;
		children?: Snippet;
		action?: Snippet;
	}

	let {
		variant = 'info',
		message = '',
		label = 'Notice',
		children,
		action,
	}: Props = $props();
</script>

<div
	class="notice"
	class:notice-info={variant === 'info'}
	class:notice-warning={variant === 'warning'}
	role="status"
	aria-label={label}
>
	<div class="notice-content">
		{#if message}
			<span>{message}</span>
		{:else if children}
			{@render children()}
		{/if}
	</div>
	{#if action}
		<div class="notice-action">
			{@render action()}
		</div>
	{/if}
</div>

<style>
	.notice {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: var(--space-md);
		padding: var(--space-sm) var(--space-md);
		margin-bottom: var(--space-md);
		border-left: var(--rail-banner) solid var(--info);
		background: var(--info-bg);
		color: var(--gray-700);
		font-size: var(--text-code);
	}

	.notice-warning {
		border-left-color: var(--warning);
		background: var(--warning-bg);
	}

	.notice-content {
		min-width: 0;
		flex: 1;
	}

	.notice-action {
		flex-shrink: 0;
		display: flex;
		align-items: center;
		gap: var(--space-xs);
	}
</style>
