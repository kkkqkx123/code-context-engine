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

<aside class="filter-panel surface" aria-label="Graph filters">
	<div class="panel-section filter-section surface">
		<h2 class="panel-title">Find — current view only</h2>
		<input
			class="text-input"
			type="search"
			placeholder="Node name…"
			value={search}
			oninput={handleSearchInput}
			aria-label="Highlight nodes by name"
		/>
		{#if search.trim().length >= 2}
			<div class="search-meta">
				<span class="search-count"
					>{searchMatchCount} match{searchMatchCount === 1 ? '' : 'es'}</span
				>
				<Button
					variant="ghost"
					size="xs"
					onclick={() => onFocusMatches?.()}
					disabled={searchMatchCount === 0}
				>
					Focus matches
				</Button>
			</div>
			{#if searchMatches.length > 0}
				<ul class="search-results" aria-label="Matching nodes">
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
		<h2 class="panel-title">Relation domains — current view only</h2>
		<p class="hint">
			Domain toggles affect the current view only; hidden edges stay in the
			working set for later expansion.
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
							? meta.description
							: `${meta.description} (not present in this graph)`}
					>
						<span
							class="swatch"
							style="--swatch: {meta.color}; --line-style: {relationLineStyle(
								domain,
							)}"
						></span>
						<span class="domain-name">{meta.label}</span>
						<span class="domain-state">{enabled ? 'ON' : 'OFF'}</span>
					</SelectChip>
				</li>
			{/each}
		</ul>
	</div>

	<div class="panel-section filter-section surface">
		<h2 class="panel-title">Labels</h2>
		<Toggle
			checked={showEdgeLabels}
			label="Show edge labels"
			onchange={() => onToggleEdgeLabels()}
		/>
		<p class="hint">
			Render the relation type on each edge. Disable on large graphs to reduce
			clutter.
		</p>
	</div>

	<div class="panel-section filter-section surface">
		<h2 class="panel-title">Reading the graph</h2>
		<p class="hint">
			Edge width is how much the code leans on the link: a strong relation type
			scaled up by how many call sites reach the target. A thick edge is one the
			surrounding code depends on from many places.
		</p>
		<p class="hint">
			Faint edges were deduced during resolution rather than named directly in
			the source. Edges pointing outside the project are drawn faded too.
			Guarded edges combine both attenuations and render faintest.
		</p>
		<p class="hint">
			Faded flat edges sit behind a conditional-compilation guard, so they only
			exist under that predicate. Dashed node outlines mark symbols resolved
			outside the project; transitive impact uses a solid outline so the two are
			never confused.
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
