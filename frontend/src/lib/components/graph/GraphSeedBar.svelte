<script lang="ts">
	/**
	 * Seed bar for the graph explorer.
	 *
	 * The bar is split into three semantic sections so the three different
	 * intents it serves stay visually and cognitively separate:
	 *
	 *   - Load: replace the working set with a seeded view.
	 *   - Impact: highlight dependents of a changed file or entity.
	 *   - Module: inspect module-level relations of one file.
	 *
	 * The bar owns no query logic — it binds form state and reports intent
	 * through the on* callbacks; the page executes the loads.
	 */
	import type { GraphDirection } from '$lib/api/graph';
	import Icon from '$lib/components/ui/Icon.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import { t } from '$lib/i18n/locale.svelte';

	type SeedMode = 'focus' | 'overview' | 'path' | 'subgraph';
	type ExternalEdgesMode = 'default' | 'on' | 'off';

	interface Props {
		seedMode?: SeedMode;
		seedId?: string;
		pathStart?: string;
		pathEnd?: string;
		pathDepth?: number;
		subgraphIds?: string;
		overviewLimit?: number;
		egoDepth?: number;
		egoDirection?: GraphDirection;
		impactFile?: string;
		impactMode?: 'file' | 'entity';
		impactEntity?: string;
		impactScope?: 'entity' | 'file';
		impactDepth?: number;
		serverRelationTypes?: string;
		serverIncludeExternal?: ExternalEdgesMode;
		loading?: boolean;
		impactBusy?: boolean;
		moduleLoading?: boolean;
		showClear?: boolean;
		onRunSeed: () => void;
		onRunImpact: () => void;
		onRunModule: () => void;
		onClearImpact: () => void;
	}

	let {
		seedMode = $bindable<SeedMode>('focus'),
		seedId = $bindable(''),
		pathStart = $bindable(''),
		pathEnd = $bindable(''),
		pathDepth = $bindable(10),
		subgraphIds = $bindable(''),
		overviewLimit = $bindable(400),
		egoDepth = $bindable(2),
		egoDirection = $bindable<GraphDirection>('both'),
		impactFile = $bindable(''),
		impactMode = $bindable<'file' | 'entity'>('file'),
		impactEntity = $bindable(''),
		impactScope = $bindable<'entity' | 'file'>('entity'),
		impactDepth = $bindable(10),
		serverRelationTypes = $bindable(''),
		serverIncludeExternal = $bindable<ExternalEdgesMode>('default'),
		loading = false,
		impactBusy = false,
		moduleLoading = false,
		showClear = false,
		onRunSeed,
		onRunImpact,
		onRunModule,
		onClearImpact,
	}: Props = $props();

	function handleSeedKeydown(event: KeyboardEvent) {
		if (event.key === 'Enter') {
			event.preventDefault();
			onRunSeed();
		}
	}

	function handleImpactKeydown(event: KeyboardEvent) {
		if (event.key === 'Enter') {
			onRunImpact();
		}
	}

	function handleModuleKeydown(event: KeyboardEvent) {
		if (event.key === 'Enter') {
			onRunModule();
		}
	}
</script>

<div class="seed-bar">
	<section class="seed-section surface" aria-label={t('graph.loadView')}>
		<h2 class="eyebrow-title">{t('graph.load')}</h2>
		<div class="seed-section-body">
			<div class="seed-mode" role="group" aria-label={t('graph.seedMode')}>
				<Button
					variant="tab"
					size="xs"
					active={seedMode === 'focus'}
					onclick={() => (seedMode = 'focus')}
				>
					{t('graph.focusEntity')}
				</Button>
				<Button
					variant="tab"
					size="xs"
					active={seedMode === 'overview'}
					onclick={() => (seedMode = 'overview')}
				>
					{t('graph.projectOverview')}
				</Button>
				<Button
					variant="tab"
					size="xs"
					active={seedMode === 'path'}
					onclick={() => (seedMode = 'path')}
				>
					{t('graph.findPath')}
				</Button>
				<Button
					variant="tab"
					size="xs"
					active={seedMode === 'subgraph'}
					onclick={() => (seedMode = 'subgraph')}
				>
					{t('graph.subgraph')}
				</Button>
			</div>

			{#if seedMode === 'focus'}
				<input
					class="text-input"
					type="text"
					placeholder={t('graph.seedPlaceholder')}
					bind:value={seedId}
					onkeydown={handleSeedKeydown}
					aria-label={t('graph.seedLabel')}
				/>
				<label class="graph-inline-field">
					<span class="graph-inline-label">{t('graph.depth')}</span>
					<input
						class="text-input text-input--narrow"
						type="number"
						min="1"
						max="4"
						bind:value={egoDepth}
						aria-label={t('graph.neighborhoodDepth')}
					/>
				</label>
				<label class="graph-inline-field">
					<span class="graph-inline-label">{t('graph.dir')}</span>
					<select
						class="text-input text-input--narrow"
						bind:value={egoDirection}
						aria-label={t('graph.traversalDir')}
					>
						<option value="both">both</option>
						<option value="out">out</option>
						<option value="in">in</option>
					</select>
				</label>
			{:else if seedMode === 'path'}
				<input
					class="text-input"
					type="text"
					placeholder={t('graph.pathStartPlaceholder')}
					bind:value={pathStart}
					onkeydown={handleSeedKeydown}
					aria-label={t('graph.pathStartLabel')}
				/>
				<span class="path-arrow" aria-hidden="true"
					><Icon name="arrow-right" /></span
				>
				<input
					class="text-input"
					type="text"
					placeholder={t('graph.pathEndPlaceholder')}
					bind:value={pathEnd}
					onkeydown={handleSeedKeydown}
					aria-label={t('graph.pathEndLabel')}
				/>
				<label class="graph-inline-field">
					<span class="graph-inline-label">{t('graph.depth')}</span>
					<input
						class="text-input text-input--narrow"
						type="number"
						min="1"
						max="100"
						bind:value={pathDepth}
						aria-label={t('graph.pathDepthLabel')}
					/>
				</label>
			{:else if seedMode === 'subgraph'}
				<input
					class="text-input text-input--wide"
					type="text"
					placeholder={t('graph.subgraphPlaceholder')}
					bind:value={subgraphIds}
					onkeydown={handleSeedKeydown}
					aria-label={t('graph.subgraphLabel')}
				/>
			{:else}
				<label class="graph-inline-field">
					<span class="graph-inline-label">{t('graph.limit')}</span>
					<input
						class="text-input text-input--narrow"
						type="number"
						min="1"
						max="10000"
						bind:value={overviewLimit}
						aria-label={t('graph.overviewLimit')}
					/>
				</label>
			{/if}

			<Button
				variant="primary"
				size="xs"
				onclick={onRunSeed}
				disabled={loading}
				title={t('graph.replaceWorkingSet')}
			>
				{loading ? t('graph.loading') : t('graph.load')}
			</Button>
		</div>
	</section>

	<section class="seed-section surface" aria-label={t('graph.impactAnalysis')}>
		<h2 class="eyebrow-title">{t('graph.impact')}</h2>
		<div class="seed-section-body">
			<div class="impact-mode" role="group" aria-label={t('graph.impactMode')}>
				<Button
					variant="tab"
					size="xs"
					active={impactMode === 'file'}
					onclick={() => (impactMode = 'file')}
				>
					{t('graph.file')}
				</Button>
				<Button
					variant="tab"
					size="xs"
					active={impactMode === 'entity'}
					onclick={() => (impactMode = 'entity')}
				>
					{t('graph.entity')}
				</Button>
			</div>
			{#if impactMode === 'file'}
				<input
					class="text-input text-input--inline"
					type="text"
					placeholder={t('graph.impactFilePlaceholder')}
					bind:value={impactFile}
					onkeydown={handleImpactKeydown}
					aria-label={t('graph.impactFileLabel')}
				/>
			{:else}
				<input
					class="text-input text-input--inline"
					type="text"
					placeholder={t('graph.impactEntityPlaceholder')}
					bind:value={impactEntity}
					onkeydown={handleImpactKeydown}
					aria-label={t('graph.impactEntityLabel')}
				/>
				<label class="graph-inline-field">
					<span class="graph-inline-label">{t('graph.scope')}</span>
					<select
						class="text-input text-input--narrow"
						bind:value={impactScope}
						aria-label={t('graph.impactScopeLabel')}
					>
						<option value="entity">entity</option>
						<option value="file">file</option>
					</select>
				</label>
				<label class="graph-inline-field">
					<span class="graph-inline-label">{t('graph.depth')}</span>
					<input
						class="text-input text-input--narrow"
						type="number"
						min="1"
						max="50"
						bind:value={impactDepth}
						aria-label={t('graph.impactDepthLabel')}
					/>
				</label>
			{/if}
			<Button
				variant="secondary"
				size="xs"
				onclick={onRunImpact}
				disabled={impactBusy}
				title={t('graph.highlightDependents')}
			>
				{impactBusy ? t('graph.analyzing') : t('graph.impact')}
			</Button>
			{#if showClear}
				<Button
					variant="secondary"
					size="xs"
					onclick={onClearImpact}
					title={t('graph.clearImpact')}
				>
					{t('graph.clear')}
				</Button>
			{/if}
		</div>
	</section>

	<section class="seed-section surface" aria-label={t('graph.moduleRelations')}>
		<h2 class="eyebrow-title">{t('graph.module')}</h2>
		<div class="seed-section-body">
			<input
				class="text-input text-input--inline"
				type="text"
				placeholder={t('graph.moduleFilePlaceholder')}
				bind:value={impactFile}
				onkeydown={handleModuleKeydown}
				aria-label={t('graph.moduleFileLabel')}
			/>
			<Button
				variant="secondary"
				size="xs"
				onclick={onRunModule}
				disabled={moduleLoading}
				title={t('graph.queryModule')}
			>
				{moduleLoading ? t('graph.querying') : t('graph.module')}
			</Button>
		</div>
	</section>
</div>

<details class="adv-filter" aria-label={t('graph.serverFilters')}>
	<summary>{t('graph.advFilters')}</summary>
	<div class="adv-filter-body">
		<label class="graph-inline-field">
			<span class="graph-inline-label">{t('graph.relationTypes')}</span>
			<input
				class="text-input text-input--wide"
				type="text"
				placeholder={t('graph.relationTypesPlaceholder')}
				bind:value={serverRelationTypes}
				aria-label={t('graph.relationTypesLabel')}
			/>
		</label>
		<label class="graph-inline-field">
			<span class="graph-inline-label">{t('graph.externalEdges')}</span>
			<select
				class="text-input text-input--narrow"
				bind:value={serverIncludeExternal}
				aria-label={t('graph.serverExternalLabel')}
			>
				<option value="default">default</option>
				<option value="on">on</option>
				<option value="off">off</option>
			</select>
		</label>
		<span class="adv-filter-hint">
			{t('graph.serverFiltersHint')}
		</span>
	</div>
</details>

<style>
	.seed-bar {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(260px, 1fr));
		gap: var(--space-sm);
		margin-bottom: var(--space-md);
	}

	.seed-section {
		display: flex;
		flex-direction: column;
		gap: var(--space-xs);
		padding: var(--space-sm);
		background: var(--white);
	}

	.seed-section-body {
		display: flex;
		align-items: center;
		gap: var(--space-xs);
		flex-wrap: wrap;
	}

	.seed-mode,
	.impact-mode {
		display: flex;
		border: var(--border-soft);
		width: fit-content;
	}

	.path-arrow {
		font-family: var(--font-mono);
		color: var(--gray-500);
	}

	.adv-filter {
		border: var(--border-soft);
		border-top: none;
		margin: -0.25rem 0 var(--space-md);
		padding: 0.4rem var(--space-sm);
		font-family: var(--font-mono);
		font-size: var(--text-sm);
		color: var(--gray-600);
	}

	.adv-filter summary {
		cursor: pointer;
		font-size: var(--text-micro);
		text-transform: uppercase;
		letter-spacing: var(--tracking-wider);
		color: var(--gray-500);
	}

	.adv-filter-body {
		display: flex;
		align-items: center;
		gap: var(--space-sm);
		flex-wrap: wrap;
		padding-top: var(--space-xs);
	}

	.adv-filter-hint {
		font-size: var(--text-micro);
		color: var(--gray-500);
	}

	@media (max-width: 900px) {
		.seed-bar {
			grid-template-columns: 1fr;
		}
	}
</style>
