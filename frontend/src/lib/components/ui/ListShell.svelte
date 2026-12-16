<script lang="ts">
	/**
	 * List state shell: fixed toolbar → count → body → pagination order for
	 * every result collection. Pages pass filter and count markup as
	 * snippets; loading, empty and paging rows come from this shell so list
	 * states cannot drift per page. Tables, card stacks and selectable rows
	 * all render as the body snippet.
	 */
	import type { Snippet } from 'svelte';
	import Pagination, { type PageMode } from './Pagination.svelte';
	import EmptyState from './EmptyState.svelte';
	import LoadingState from './LoadingState.svelte';
	import { t } from '$lib/i18n/locale.svelte';

	interface ListPaging {
		mode: PageMode;
		page: number;
		total: number | null;
		onPrev: () => void;
		onNext: () => void;
		prevDisabled?: boolean;
		nextDisabled?: boolean;
		prevLabel?: string;
		nextLabel?: string;
		size?: 'xs' | 'sm' | 'md' | 'lg';
	}

	interface Props {
		loading?: boolean;
		loadingMessage?: string;
		empty?: boolean;
		emptyMessage?: string;
		emptyHint?: string;
		/** Omitted when the list has no paging (full tables, live feeds). */
		paging?: ListPaging | null;
		toolbar?: Snippet;
		header?: Snippet;
		children?: Snippet;
	}

	let {
		loading = false,
		loadingMessage,
		empty = false,
		emptyMessage,
		emptyHint = '',
		paging = null,
		toolbar,
		header,
		children,
	}: Props = $props();
</script>

<div class="list-shell">
	{#if toolbar}
		{@render toolbar()}
	{/if}
	{#if header}
		{@render header()}
	{/if}
	{#if loading}
		<LoadingState message={loadingMessage ?? t('common.loading')} />
	{:else if empty}
		<EmptyState
			message={emptyMessage ?? t('common.noResults')}
			hint={emptyHint}
		/>
	{:else}
		{@render children?.()}
		{#if paging}
			<Pagination
				mode={paging.mode}
				page={paging.page}
				total={paging.total}
				onPrev={paging.onPrev}
				onNext={paging.onNext}
				prevDisabled={paging.prevDisabled}
				nextDisabled={paging.nextDisabled}
				prevLabel={paging.prevLabel}
				nextLabel={paging.nextLabel}
				size={paging.size}
			/>
		{/if}
	{/if}
</div>
