<script lang="ts">
	/**
	 * Entity full-text search view of the query workbench.
	 *
	 * Query, kind filter and result limit live in the address bar so a shared
	 * URL reproduces the same view. The view follows the globally selected
	 * project, like every other query surface.
	 */
	import { onMount } from 'svelte';
	import Card from '$lib/components/ui/Card.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import InlineError from '$lib/components/ui/InlineError.svelte';
	import ErrorBanner from '$lib/components/ui/ErrorBanner.svelte';
	import ListShell from '$lib/components/ui/ListShell.svelte';
	import SymbolCandidatePanel from '$lib/components/ui/SymbolCandidatePanel.svelte';
	import { searchApi, type EntitySearchResultItem } from '$lib/api/search';
	import { entityStore } from '$lib/stores/entities.svelte';
	import { projectStore } from '$lib/stores/project.svelte';
	import { projectChangeEffect } from '$lib/utils/project-change.svelte';
	import {
		readParam,
		readSearchParams,
		replaceSearchParams,
	} from '$lib/utils/url-state';
	import {
		createAppError,
		ERROR_CODES,
		toAppError,
		type AppError,
	} from '$lib/utils/errors';
	import { t } from '$lib/i18n/locale.svelte';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';

	const KIND_OPTIONS = [
		'function',
		'method',
		'class',
		'struct',
		'interface',
		'trait',
		'impl',
	];
	const LIMIT_OPTIONS = [20, 50, 100];

	function urlParam(key: string): string {
		return readParam(key) ?? '';
	}

	function initialLimit(): number {
		const parsed = Number(urlParam('limit'));
		return LIMIT_OPTIONS.includes(parsed) ? parsed : 50;
	}

	function initialKind(): string {
		const kind = urlParam('kind');
		return KIND_OPTIONS.includes(kind) ? kind : '';
	}

	let query = $state(urlParam('q'));
	let kindFilter = $state(initialKind());
	let limit = $state(initialLimit());
	let results = $state<EntitySearchResultItem[]>([]);
	let total = $state(0);
	let elapsedMs = $state(0);
	let loading = $state(false);
	let searched = $state(false);
	let validationError = $state<AppError | null>(null);
	let searchError = $state<AppError | null>(null);
	let classificationLimit = $state(50);
	let classificationBusy = $state(false);

	let candidates = $derived(searchError?.candidates ?? []);

	function syncUrl() {
		const params = readSearchParams();
		const trimmed = query.trim();
		if (trimmed) params.set('q', trimmed);
		else params.delete('q');
		if (kindFilter) params.set('kind', kindFilter);
		else params.delete('kind');
		params.set('limit', String(limit));
		params.set('view', 'entities');
		replaceSearchParams(params);
	}

	async function runSearch() {
		const trimmed = query.trim();
		if (!trimmed) {
			validationError = createAppError(
				ERROR_CODES.INVALID_INPUT,
				t('entities.enterTerm'),
				{ field: 'query' },
			);
			return;
		}
		validationError = null;
		loading = true;
		searchError = null;
		try {
			const response = await searchApi.entitySearch({
				query: trimmed,
				project_id: projectStore.currentProjectId,
				kinds: kindFilter ? [kindFilter] : undefined,
				limit,
			});
			results = response.items;
			total = response.total ?? 0;
			elapsedMs = response.elapsed_ms;
			searched = true;
			syncUrl();
		} catch (e) {
			searchError = toAppError(e, t('entities.searchFailed'));
		} finally {
			loading = false;
		}
	}

	onMount(() => {
		if (query.trim()) void runSearch();
	});

	// Listed entities belong to the project they were searched under.
	projectChangeEffect(() => {
		results = [];
		searched = false;
		searchError = null;
		validationError = null;
		entityStore.clear();
		if (query.trim()) void runSearch();
	});

	async function runClassificationStats() {
		classificationBusy = true;
		try {
			await entityStore.loadClassificationStats();
		} finally {
			classificationBusy = false;
		}
	}

	async function runClassificationDetail(category: string) {
		classificationBusy = true;
		try {
			await entityStore.loadRelationsByClassification(
				category,
				classificationLimit,
			);
		} finally {
			classificationBusy = false;
		}
	}

	/** Detail-page id: stable symbol id when present, else the file anchor. */
	function entityIdOf(entity: EntitySearchResultItem): string {
		return entity.stable_id ?? String(entity.file_id);
	}

	function kindBadgeVariant(
		kind: string,
	): 'info' | 'active' | 'warning' | 'default' {
		if (kind === 'function' || kind === 'method') return 'info';
		if (kind === 'class' || kind === 'struct') return 'active';
		if (kind === 'interface' || kind === 'trait') return 'warning';
		return 'default';
	}

	function truncateSignature(signature: string | null | undefined): string {
		if (!signature) return '-';
		const oneLine = signature.replace(/\s+/g, ' ').trim();
		return oneLine.length > 96 ? `${oneLine.slice(0, 96)}...` : oneLine;
	}
</script>

<Card
	title={t('entities.searchTitle')}
	subtitle={t('entities.searchSubtitle', { limit })}
>
	<div class="tool-form-row">
		<input
			class="text-input"
			type="text"
			bind:value={query}
			placeholder={t('entities.queryPlaceholder')}
			aria-label={t('entities.queryLabel')}
			onkeydown={(e) => {
				if (e.key === 'Enter') runSearch();
			}}
		/>
		<select
			class="select"
			bind:value={kindFilter}
			aria-label={t('entities.kindFilter')}
		>
			<option value="">{t('entities.allKinds')}</option>
			{#each KIND_OPTIONS as kind (kind)}
				<option value={kind}>{kind}</option>
			{/each}
		</select>
		<select
			class="select"
			bind:value={limit}
			aria-label={t('entities.limitLabel')}
		>
			{#each LIMIT_OPTIONS as option (option)}
				<option value={option}>{option}</option>
			{/each}
		</select>
		<Button variant="secondary" onclick={runSearch} disabled={loading}>
			{loading ? t('entities.searching') : t('entities.search')}
		</Button>
	</div>

	{#if validationError}
		<InlineError
			message={validationError.message}
			code={validationError.code}
			hint={validationError.hint}
		/>
	{/if}

	{#if searchError}
		<ErrorBanner
			message={searchError.message}
			code={searchError.code}
			hint={searchError.hint}
			onRetry={searchError.retryable ? () => void runSearch() : undefined}
		/>
		{#if candidates.length > 0}
			<SymbolCandidatePanel
				{candidates}
				onPick={(candidate) => {
					query = candidate.scoped_name;
					void runSearch();
				}}
			/>
		{/if}
	{:else}
		<ListShell
			{loading}
			loadingMessage={t('entities.searchingEntities')}
			empty={results.length === 0}
			emptyMessage={searched ? t('entities.noMatch') : t('entities.searchHint')}
			emptyHint={searched ? '' : t('entities.searchHint2')}
		>
			{#snippet header()}
				{#if results.length > 0}
					<span class="list-count">
						{t('entities.matchCount', {
							count: results.length,
							total,
							elapsed: elapsedMs,
						})}
					</span>
				{/if}
			{/snippet}
			<div class="table-wrap">
				<table class="table">
					<thead>
						<tr>
							<th>{t('entities.colName')}</th>
							<th>{t('entities.colKind')}</th>
							<th>{t('entities.colSignature')}</th>
							<th>{t('entities.colFile')}</th>
							<th>{t('entities.colLines')}</th>
						</tr>
					</thead>
					<tbody>
						{#each results as entity (entityIdOf(entity))}
							<tr>
								<td>
									<a
										class="entity-link"
										href={resolve(`/entities/${entityIdOf(entity)}`)}
										onclick={(e) => {
											e.preventDefault();
											goto(resolve(`/entities/${entityIdOf(entity)}`));
										}}
									>
										{entity.name}
									</a>
								</td>
								<td>
									<Badge
										label={entity.kind}
										variant={kindBadgeVariant(entity.kind)}
									/>
								</td>
								<td class="cell-signature">
									{truncateSignature(entity.signature)}
								</td>
								<td class="cell-mono">#{entity.file_id}</td>
								<td class="cell-mono">
									{#if entity.start_line !== null && entity.start_line !== undefined}
										{entity.start_line}{entity.end_line !== null &&
										entity.end_line !== undefined
											? `-${entity.end_line}`
											: ''}
									{:else}
										-
									{/if}
								</td>
							</tr>
						{/each}
					</tbody>
				</table>
			</div>
			{#if entityStore.classificationRelations.length > 0}
				<div class="list-count">
					{t('entities.relationsCount', {
						category: entityStore.classificationCategory ?? '',
						count: entityStore.classificationRelations.length,
					})}
				</div>
				<div class="table-wrap">
					<table class="table">
						<thead>
							<tr>
								<th>{t('entities.colCaller')}</th>
								<th>{t('entities.colCallee')}</th>
								<th>{t('entities.colType')}</th>
								<th>{t('entities.colTarget')}</th>
								<th>{t('entities.colCallSite')}</th>
							</tr>
						</thead>
						<tbody>
							{#each entityStore.classificationRelations as relation (relation.caller_stable_id + ':' + relation.callee_name + ':' + relation.call_line)}
								<tr>
									<td class="cell-mono">{relation.caller_name}</td>
									<td class="cell-mono">{relation.callee_name}</td>
									<td class="cell-mono">{relation.relation_type}</td>
									<td class="cell-mono">{relation.external_target ?? '—'}</td>
									<td class="cell-signature">
										{relation.caller_file_path}:{relation.call_line}
									</td>
								</tr>
							{/each}
						</tbody>
					</table>
				</div>
			{/if}
		</ListShell>
	{/if}
</Card>

<Card
	title={t('entities.classification')}
	subtitle={t('entities.classificationSubtitle')}
>
	<div class="tool-form-row">
		<label class="form-label" for="classification-limit">
			{t('entities.detailLimit')}
		</label>
		<select
			id="classification-limit"
			class="select"
			bind:value={classificationLimit}
			aria-label={t('entities.classificationLimitLabel')}
		>
			{#each LIMIT_OPTIONS as option (option)}
				<option value={option}>{option}</option>
			{/each}
		</select>
		<Button
			variant="secondary"
			onclick={runClassificationStats}
			disabled={classificationBusy}
		>
			{classificationBusy ? t('common.loading') : t('entities.loadStats')}
		</Button>
	</div>

	{#if entityStore.error}
		<InlineError
			message={entityStore.error.message}
			code={entityStore.error.code}
			hint={entityStore.error.hint}
		/>
	{:else}
		<ListShell
			loading={classificationBusy && !entityStore.classificationStats}
			loadingMessage={t('entities.loadingClassification')}
			empty={!entityStore.classificationStats}
			emptyMessage={t('entities.loadCounts')}
		>
			{#snippet header()}
				{#if entityStore.classificationStats}
					<span class="list-count">
						{t('entities.classifiedRelations', {
							total: entityStore.classificationStats.total,
						})}
						{#if entityStore.classificationCategory}
							· {t('entities.showingIn', {
								count: entityStore.classificationRelations.length,
								category: entityStore.classificationCategory ?? '',
							})}
						{/if}
					</span>
				{/if}
			{/snippet}
			<div class="table-wrap">
				<table class="table">
					<thead>
						<tr>
							<th>{t('entities.colCategory')}</th>
							<th>{t('entities.colCount')}</th>
							<th></th>
						</tr>
					</thead>
					<tbody>
						{#each Object.entries(entityStore.classificationStats!.stats) as [category, count] (category)}
							<tr>
								<td class="cell-mono">{category}</td>
								<td class="cell-mono">{count}</td>
								<td>
									<Button
										variant="secondary"
										onclick={() => runClassificationDetail(category)}
										disabled={classificationBusy}
									>
										{t('entities.detail')}
									</Button>
								</td>
							</tr>
						{/each}
					</tbody>
				</table>
			</div>
		</ListShell>
	{/if}
</Card>

<style>
	.entity-link {
		color: var(--black);
		font-family: var(--font-mono);
		font-size: var(--text-lg);
		font-weight: 700;
		text-decoration: none;
		border-bottom: 1px solid var(--accent);
	}

	.entity-link:hover {
		color: var(--accent);
	}

	.cell-signature {
		font-family: var(--font-mono);
		font-size: var(--text-sm);
		color: var(--gray-600);
		max-width: 380px;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.cell-mono {
		font-family: var(--font-mono);
		font-size: var(--text-sm);
		color: var(--gray-600);
		white-space: nowrap;
	}
</style>
