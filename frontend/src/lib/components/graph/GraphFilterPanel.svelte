<script lang="ts">
	/**
	 * Relation domain and node search controls.
	 *
	 * Domain toggles drive edge visibility and the search box highlights
	 * matching nodes while dimming the rest.
	 */
	import {
		RELATION_DOMAIN_ORDER,
		RELATION_DOMAINS,
		relationLineStyle,
		type RelationDomain,
	} from '$lib/utils/graph-domains';
	import SelectChip from '$lib/components/ui/SelectChip.svelte';
	import Toggle from '$lib/components/ui/Toggle.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import { t } from '$lib/i18n/locale.svelte';

	interface Props {
		domains?: RelationDomain[];
		/** Domains actually present in the current graph, used to disable empty toggles. */
		availableDomains?: RelationDomain[];
		search?: string;
		showEdgeLabels?: boolean;
		searchMatchCount?: number;
		/** Top matching nodes for the current search, used for quick jump. */
		searchMatches?: Array<{ id: string; label: string }>;
		onToggleDomain?: (domain: RelationDomain) => void;
		onSearch?: (value: string) => void;
		onToggleEdgeLabels?: () => void;
		onFocusMatches?: () => void;
		onPickMatch?: (nodeId: string) => void;
	}

	let {
		domains = [],
		availableDomains = RELATION_DOMAIN_ORDER,
		search = $bindable(''),
		showEdgeLabels = $bindable(false),
		searchMatchCount = 0,
		searchMatches = [],
		onToggleDomain = () => {},
		onSearch = () => {},
		onToggleEdgeLabels = () => {},
		onFocusMatches = () => {},
		onPickMatch = () => {},
	}: Props = $props();

	let available = $derived(new Set(availableDomains));

	function handleSearchInput(event: Event) {
		const value = (event.currentTarget as HTMLInputElement).value;
		search = value;
		onSearch(value);
	}
</script>

<aside class="filter-panel surface" aria-label={t('graph.filters')}>
	<div class="panel-section filter-section surface">
		<h2 class="panel-title">{t('graph.findView')}</h2>
		<input
			class="text-input"
			type="search"
			placeholder={t('graph.nodeNamePlaceholder')}
			value={search}
			oninput={handleSearchInput}
			aria-label={t('graph.highlightNodes')}
		/>
		{#if search.trim().length >= 2}
			<div class="search-meta">
				<span class="search-count"
					>{searchMatchCount === 1
						? t('graph.matchOne', { count: searchMatchCount })
						: t('graph.matchMany', { count: searchMatchCount })}</span
				>
				<Button
					variant="ghost"
					size="xs"
					onclick={() => onFocusMatches?.()}
					disabled={searchMatchCount === 0}
				>
					{t('graph.focusMatches')}
				</Button>
			</div>
			{#if searchMatches.length > 0}
				<ul class="search-results" aria-label={t('graph.matchingNodes')}>
					{#each searchMatches as match (match.id)}
						<li>
							<Button
								variant="ghost"
								size="xs"
								onclick={() => onPickMatch(match.id)}
								title={match.id}
							>
								{match.label}
							</Button>
						</li>
					{/each}
				</ul>
			{/if}
		{/if}
	</div>

	<div class="panel-section filter-section surface">
		<h2 class="panel-title">{t('graph.domainsView')}</h2>
		<p class="hint">
			{t('graph.domainHint')}
		</p>
		<ul class="domain-list">
			{#each RELATION_DOMAIN_ORDER as domain (domain)}
				{@const meta = RELATION_DOMAINS[domain]}
				{@const enabled = domains.includes(domain)}
				{@const present = available.has(domain)}
				<li>
					<SelectChip
						selected={enabled}
						disabled={!present}
						onclick={() => onToggleDomain(domain)}
						title={present
							? t(meta.descriptionKey)
							: t('graph.notPresent', { desc: t(meta.descriptionKey) })}
					>
						<span
							class="swatch"
							style="--swatch: {meta.color}; --line-style: {relationLineStyle(
								domain,
							)}"
						></span>
						<span class="domain-name">{t(meta.labelKey)}</span>
						<span class="domain-state"
							>{enabled ? t('search.on') : t('search.off')}</span
						>
					</SelectChip>
				</li>
			{/each}
		</ul>
	</div>

	<div class="panel-section filter-section surface">
		<h2 class="panel-title">{t('graph.labels')}</h2>
		<Toggle
			checked={showEdgeLabels}
			label={t('graph.showEdgeLabels')}
			onchange={() => onToggleEdgeLabels()}
		/>
		<p class="hint">
			{t('graph.edgeLabelsHint')}
		</p>
	</div>

	<div class="panel-section filter-section surface">
		<h2 class="panel-title">{t('graph.reading')}</h2>
		<p class="hint">
			{t('graph.reading1')}
		</p>
		<p class="hint">
			{t('graph.reading2')}
		</p>
		<p class="hint">
			{t('graph.reading3')}
		</p>
	</div>
</aside>

<style>
	.filter-panel {
		display: flex;
		flex-direction: column;
		gap: var(--space-lg);
		padding: var(--space-md);
		background: var(--white);
		min-width: 210px;
	}

	/* Vertical rhythm inside a panel section; the border and padding stay
	   with the global .panel-section. */
	.filter-section {
		display: flex;
		flex-direction: column;
		gap: var(--space-xs);
	}

	.search-meta {
		display: flex;
		align-items: center;
		gap: var(--space-xs);
		font-family: var(--font-mono);
		font-size: var(--text-xs);
	}

	.search-count {
		color: var(--gray-500);
	}

	.search-results {
		list-style: none;
		display: flex;
		flex-direction: column;
		gap: var(--space-2xs);
		margin: 0;
		padding: 0;
		max-height: 180px;
		overflow-y: auto;
	}

	.search-results :global(button) {
		max-width: 100%;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.domain-list {
		list-style: none;
		display: flex;
		flex-direction: column;
		gap: var(--space-2xs);
	}

	.domain-list :global(.select-chip) {
		display: grid;
		grid-template-columns: auto 1fr auto;
	}

	.domain-state {
		font-size: var(--text-micro);
		letter-spacing: var(--tracking-widest);
	}

	.swatch {
		display: block;
		width: 18px;
		height: 0;
		border-top-width: 3px;
		border-top-color: var(--swatch);
		border-top-style: var(--line-style, solid);
	}

	.hint {
		font-size: var(--text-sm);
		color: var(--gray-500);
		margin: 0;
		line-height: 1.4;
	}
</style>
