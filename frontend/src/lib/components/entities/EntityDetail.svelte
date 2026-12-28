<script lang="ts">
	import type { FunctionInfo } from '$lib/api/entities';
	import type { CallChainNode } from '$lib/api/search';
	import CodeBlock from '../ui/CodeBlock.svelte';
	import Badge from '../ui/Badge.svelte';
	import DescriptionList from '../ui/DescriptionList.svelte';
	import { t } from '$lib/i18n/locale.svelte';

	interface Props {
		func?: FunctionInfo | null;
		calls?: CallChainNode[];
		callers?: CallChainNode[];
		onNavigate?: (id: string) => void;
	}

	let {
		func = null,
		calls = [],
		callers = [],
		onNavigate = () => {},
	}: Props = $props();

	function handleNavigate(id: string) {
		onNavigate(id);
	}

	let showAllCallers = $state(false);
	let allCallees = $state(false);
</script>

<div class="entity-detail">
	{#if func}
		<div class="entity-header">
			<h2 class="entity-name">{func.name}</h2>
			<div class="entity-badges">
				<Badge variant="active">FUNCTION</Badge>
			</div>
		</div>

		<DescriptionList
			label={t('entities.location')}
			items={[
				{ term: t('entities.fileTerm'), value: func.file_path, mono: true },
				{
					term: t('entities.linesTerm'),
					value: `${func.start_line}-${func.end_line}`,
					mono: true,
				},
			]}
		/>

		{#if func.signature}
			<div class="signature-section">
				<h3 class="eyebrow-title">{t('entities.signatureTitle')}</h3>
				<CodeBlock code={func.signature} language="text" />
			</div>
		{/if}

		{#if func.doc_comment}
			<div class="description-section">
				<h3 class="eyebrow-title">{t('entities.descriptionTitle')}</h3>
				<p class="description-text">{func.doc_comment}</p>
			</div>
		{/if}
	{/if}

	{#if callers && callers.length > 0}
		<div class="relationships-section">
			<h3 class="eyebrow-title">
				{t('entities.calledBy', { count: callers.length })}
			</h3>
			<ul class="scroll-list">
				{#each callers.slice(0, showAllCallers ? callers.length : 10) as caller (caller.function_id)}
					<li>
						<button
							type="button"
							class="selectable-row"
							onclick={() =>
								caller.function_id && handleNavigate(caller.function_id)}
						>
							<span class="item-name">{caller.function_name}</span>
							<span class="item-location"
								>{caller.file_path}:{caller.call_line ?? ''}</span
							>
						</button>
					</li>
				{/each}
				{#if callers.length > 10}
					<button
						type="button"
						class="more-toggle"
						onclick={() => (showAllCallers = !showAllCallers)}
					>
						{showAllCallers
							? t('entities.showFewer')
							: t('entities.showMore', { count: callers.length - 10 })}
					</button>
				{/if}
			</ul>
		</div>
	{/if}

	{#if calls && calls.length > 0}
		<div class="relationships-section">
			<h3 class="eyebrow-title">
				{t('entities.callsTitle', { count: calls.length })}
			</h3>
			<ul class="scroll-list">
				{#each calls.slice(0, allCallees ? calls.length : 10) as call (call.function_id)}
					<li>
						<button
							type="button"
							class="selectable-row"
							onclick={() =>
								call.function_id && handleNavigate(call.function_id)}
						>
							<span class="item-name">{call.function_name}</span>
							<span class="item-location"
								>{call.file_path}:{call.call_line ?? ''}</span
							>
						</button>
					</li>
				{/each}
				{#if calls.length > 10}
					<button
						type="button"
						class="more-toggle"
						onclick={() => (allCallees = !allCallees)}
					>
						{allCallees
							? t('entities.showFewer')
							: t('entities.showMore', { count: calls.length - 10 })}
					</button>
				{/if}
			</ul>
		</div>
	{/if}
</div>

<style>
	.entity-detail {
		display: grid;
		gap: var(--space-xl);
	}

	.entity-header {
		display: grid;
		grid-template-columns: 1fr auto;
		gap: var(--space-md);
		align-items: start;
		padding-bottom: var(--space-lg);
		border-bottom: var(--border-muted);
	}

	.entity-name {
		font-family: var(--font-sans);
		font-size: var(--text-title);
		font-weight: 700;
		letter-spacing: var(--tracking-tight);
		line-height: var(--leading-tight);
		margin: 0;
	}

	.entity-badges {
		display: flex;
		gap: var(--space-xs);
	}

	.signature-section,
	.description-section,
	.relationships-section {
		border-top: var(--border-muted);
		padding-top: var(--space-lg);
	}

	.description-text {
		font-family: var(--font-sans);
		font-size: var(--text-body);
		line-height: var(--leading-relaxed);
		color: var(--gray-600);
	}

	.item-name {
		font-family: var(--font-sans);
		font-weight: 700;
	}

	.item-location {
		font-family: var(--font-mono);
		font-size: var(--text-md);
		color: var(--gray-500);
	}
</style>
