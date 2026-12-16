<script lang="ts">
	/**
	 * Previous/next page row. Renders the global .pagination pattern.
	 * Paging semantics are explicit: offset jumps between precomputed
	 * pages over a known total, cumulative grows one query range (the
	 * backend has no offset, so Next refetches with a larger limit and
	 * keeps already loaded rows).
	 */
	import Button from './Button.svelte';
	import { t } from '$lib/i18n/locale.svelte';

	/** Offset pages a known total; cumulative extends a single range. */
	export type PageMode = 'offset' | 'cumulative';

	interface Props {
		page: number;
		/** Known page count for offset; always null for cumulative. */
		total: number | null;
		mode: PageMode;
		onPrev: () => void;
		onNext: () => void;
		prevDisabled?: boolean;
		nextDisabled?: boolean;
		prevLabel?: string;
		nextLabel?: string;
		size?: 'xs' | 'sm' | 'md' | 'lg';
		label?: string;
	}

	let {
		page,
		total,
		mode,
		onPrev,
		onNext,
		prevDisabled = false,
		nextDisabled = false,
		prevLabel,
		nextLabel,
		size = 'md',
		label,
	}: Props = $props();

	let info = $derived(
		mode === 'offset'
			? t('common.pageOf', { page, total: total ?? 0 })
			: t('common.page', { page }),
	);
</script>

<div class="pagination-group">
	<div
		class="pagination"
		role="navigation"
		aria-label={label ?? t('common.pagination')}
	>
		<Button variant="secondary" {size} onclick={onPrev} disabled={prevDisabled}>
			{prevLabel ?? t('common.previous')}
		</Button>
		<span class="page-info">{info}</span>
		<Button variant="secondary" {size} onclick={onNext} disabled={nextDisabled}>
			{nextLabel ?? t('common.next')}
		</Button>
	</div>
	{#if mode === 'cumulative'}
		<p class="pagination-hint">
			{t('common.cumulativeHint')}
		</p>
	{/if}
</div>

<style>
	.pagination-hint {
		margin: var(--space-xs) 0 0;
		text-align: center;
		font-family: var(--font-mono);
		font-size: var(--text-sm);
		color: var(--gray-500);
	}
</style>
