<script lang="ts">
	/**
	 * Metric card for overview KPI rows. Renders the global .kpi-card pattern
	 * inside a .kpi-grid parent. Pass a plain value, or children for custom
	 * content such as a Badge.
	 */
	import type { Snippet } from 'svelte';

	interface Props {
		label: string;
		value?: string;
		meta?: string;
		/** Compact density is for badge/status KPI rows only; rows that
		 *  present a large metric value keep the standard density. */
		density?: 'default' | 'compact';
		children?: Snippet;
	}

	let {
		label,
		value = '',
		meta = '',
		density = 'default',
		children,
	}: Props = $props();
</script>

<div class="kpi-card" class:kpi-compact={density === 'compact'}>
	<span class="kpi-label">{label}</span>
	{#if children}
		{@render children()}
	{:else}
		<span class="kpi-value">{value}</span>
	{/if}
	{#if meta}
		<span class="kpi-meta">{meta}</span>
	{/if}
</div>

<style>
	/* Compact shares the compact Card padding token so both tile kinds
	   step down together; the value size only shrinks when a value is
	   actually rendered. */
	.kpi-compact {
		padding: var(--space-md);
		gap: var(--space-2xs);
	}

	.kpi-compact .kpi-value {
		font-size: var(--text-title);
	}
</style>
