<script lang="ts">
	/**
	 * Node inspector for the graph explorer: selected node metadata, action
	 * buttons, the loaded edge list and the structural relation query.
	 *
	 * Structural results are page-local: they never join the canvas working
	 * set. A new selection invalidates the previous structural answer. The
	 * component owns the structural query state via the shared StaleQuery
	 * helper and talks to the graph store directly.
	 */
	import Badge from '$lib/components/ui/Badge.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import InlineError from '$lib/components/ui/InlineError.svelte';
	import EmptyState from '$lib/components/ui/EmptyState.svelte';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { graphStore } from '$lib/stores/graph.svelte';
	import { watchStore } from '$lib/stores/watch.svelte';
	import { StaleQuery } from '$lib/stores/stale-query.svelte';
	import {
		CONFIDENCE_META,
		NODE_KINDS,
		domainLabelKey,
		edgeConfidence,
		normalizeNodeKind,
		relationLabel,
	} from '$lib/utils/graph-domains';
	import { clampPositive } from '$lib/utils/graph-params';
	import { t } from '$lib/i18n/locale.svelte';
	import type {
		GraphEdge,
		GraphNode,
		GraphStructuralResponse,
	} from '$lib/api/graph';

	// Backend-defined structural relation families.
	const STRUCTURAL_KINDS = [
		'trait_bound',
		'child_elements',
		'parent_element',
		'event_handlers',
		'handler_elements',
		'parameter_bindings',
		'template_references',
		'template_ref_owners',
	] as const;
	type StructuralKind = (typeof STRUCTURAL_KINDS)[number];

	interface Props {
		node: GraphNode | null;
		edges: GraphEdge[];
		/** Component (community) id per node id, from the graph store meta. */
		communities: Record<string, number>;
		onExpand: (nodeId: string) => void;
		onCenter: (nodeId: string) => void;
		onFocusEntity: (entityId: string) => void;
	}

	let { node, edges, communities, onExpand, onCenter, onFocusEntity }: Props =
		$props();

	let structuralKind = $state<StructuralKind>('child_elements');
	let structuralDirection = $state<'out' | 'in'>('out');
	let structuralLimit = $state(200);
	let structuralFor = $state<string | null>(null);
	let query = new StaleQuery<GraphStructuralResponse>(
		() => watchStore.status?.relation_epoch ?? null,
	);

	// A new selection invalidates the previous structural answer.
	$effect(() => {
		void node;
		query.reset();
		structuralFor = null;
	});

	async function runStructural() {
		if (node === null) return;
		const subject = node;
		const limit = clampPositive(structuralLimit, 200, 2000);
		const ok = await query.run(() =>
			graphStore.loadStructural({
				entityId: subject.id,
				kind: structuralKind,
				direction: structuralDirection,
				limit,
			}),
		);
		if (ok) {
			structuralFor = subject.id;
		}
	}

	function openEntity(entityId: string) {
		goto(resolve(`/entities/${encodeURIComponent(entityId)}`));
	}
</script>

<aside class="inspector surface" aria-label={t('graph.nodeInspector')}>
	{#if node}
		<h2 class="inspector-title">{node.label}</h2>
		<dl class="meta-list">
			<dt class="mono-label">{t('graph.kindTerm')}</dt>
			<dd>
				{node.kind}
				<span class="kind-note">
					{t(NODE_KINDS[normalizeNodeKind(node.kind)].descriptionKey)}
				</span>
			</dd>
			<dt class="mono-label">{t('graph.locationTerm')}</dt>
			<dd class="font-mono">
				{node.source_file || node.source_location
					? `${node.source_file || '—'}:${node.source_location || ''}`
					: '—'}
			</dd>
			<dt class="mono-label">{t('graph.communityTerm')}</dt>
			<dd>{communities[node.id] ?? '—'}</dd>
		</dl>

		<div class="inspector-actions">
			<Button variant="secondary" size="xs" onclick={() => openEntity(node.id)}>
				{t('search.openEntity')}
			</Button>
			<Button variant="secondary" size="xs" onclick={() => onExpand(node.id)}>
				{t('graph.expandNode')}
			</Button>
			<Button variant="secondary" size="xs" onclick={() => onCenter(node.id)}>
				{t('graph.centerNode')}
			</Button>
		</div>

		<h3 class="eyebrow-title">
			{t('graph.relations', { count: edges.length })}
		</h3>
		<ul class="relation-list">
			{#each edges.slice(0, 40) as edge (edge.source + edge.target + edge.relation)}
				{@const outgoing = edge.source === node.id}
				{@const confidence = edgeConfidence(edge.confidence)}
				{@const peerId = outgoing ? edge.target : edge.source}
				<li class="relation-item">
					<div class="relation-head">
						<Badge variant={outgoing ? 'active' : 'default'}>
							{outgoing ? 'OUT' : 'IN'}
						</Badge>
						<span class="relation-domain mono-label">
							{t(domainLabelKey(edge))}
						</span>
					</div>
					<p class="relation-name">{relationLabel(edge.relation)}</p>
					<div class="peer-actions">
						<Button
							variant="ghost"
							size="xs"
							onclick={() => onCenter(peerId)}
							title={peerId}
						>
							{peerId}
						</Button>
						<Button
							variant="ghost"
							size="xs"
							onclick={() => onFocusEntity(peerId)}
						>
							{t('graph.focusPeer')}
						</Button>
					</div>
					<p
						class="relation-confidence mono-label"
						title={t(CONFIDENCE_META[confidence].descriptionKey)}
					>
						{t(CONFIDENCE_META[confidence].labelKey)}
					</p>
					{#if edge.cfg_condition}
						<p class="relation-guard mono" title={t('graph.condGuard')}>
							cfg({edge.cfg_condition})
						</p>
					{/if}
				</li>
			{/each}
			{#if edges.length === 0}
				<li class="empty-hint empty-hint--compact">
					{t('graph.noLoadedRelations')}
				</li>
			{/if}
		</ul>

		<h3 class="eyebrow-title">
			Structural relations
			{#if query.stale}
				<Badge variant="warning" label={t('graph.stale')} />
			{/if}
		</h3>
		<div class="structural-controls">
			<label class="graph-inline-field">
				<span class="graph-inline-label">{t('graph.kind')}</span>
				<select
					class="text-input"
					bind:value={structuralKind}
					aria-label={t('graph.structuralFamily')}
				>
					{#each STRUCTURAL_KINDS as kind (kind)}
						<option value={kind}>{kind}</option>
					{/each}
				</select>
			</label>
			<label class="graph-inline-field">
				<span class="graph-inline-label">{t('graph.dir')}</span>
				<select
					class="text-input text-input--narrow"
					bind:value={structuralDirection}
					aria-label={t('graph.structuralDir')}
				>
					<option value="out">out</option>
					<option value="in">in</option>
				</select>
			</label>
			<label class="graph-inline-field">
				<span class="graph-inline-label">{t('graph.limit')}</span>
				<input
					class="text-input text-input--narrow"
					type="number"
					min="1"
					max="2000"
					bind:value={structuralLimit}
					aria-label={t('graph.structuralLimit')}
				/>
			</label>
			<Button
				variant="secondary"
				size="xs"
				onclick={runStructural}
				disabled={query.loading}
			>
				{query.loading ? t('graph.querying') : t('graph.query')}
			</Button>
		</div>
		{#if query.error}
			<InlineError
				message={query.error.message}
				code={query.error.code}
				hint={query.error.hint}
			/>
		{:else if query.data !== null && structuralFor === node.id}
			{#if query.data.relations.length === 0}
				<p class="empty-hint empty-hint--compact">
					{t('graph.noStructural', {
						kind: query.data.kind,
						direction: query.data.direction,
					})}
				</p>
			{:else}
				<p class="structural-hint">
					{query.data.relations.length === 1
						? t('graph.structuralOne')
						: t('graph.structuralMany', { count: query.data.relations.length })}
					{#if query.data.truncated}
						{t('graph.structuralTruncated', {
							total: query.data.total_relations ?? query.data.relations.length,
						})}
					{/if}
				</p>
				<ul class="relation-list structural-list">
					{#each query.data.relations as relation (relation.entity_id + relation.relation)}
						<li class="relation-item">
							<p class="relation-name">{relation.label}</p>
							<p class="relation-target mono">{relation.entity_id}</p>
							<p class="relation-meta">
								{relation.relation} · {relation.domain}
							</p>
							<p class="relation-target mono">{relation.source_file}</p>
							<div class="peer-actions">
								<Button
									variant="ghost"
									size="xs"
									onclick={() => openEntity(relation.entity_id)}
								>
									{t('graph.openPeer')}
								</Button>
								<Button
									variant="ghost"
									size="xs"
									onclick={() => onFocusEntity(relation.entity_id)}
								>
									{t('graph.focusPeer')}
								</Button>
							</div>
						</li>
					{/each}
				</ul>
			{/if}
		{:else}
			<p class="empty-hint empty-hint--compact">
				{t('graph.pickFamily')}
			</p>
		{/if}
	{:else}
		<EmptyState message={t('graph.noNode')} hint={t('graph.clickNode')} />
	{/if}
</aside>

<style>
	.inspector {
		padding: var(--space-md);
		min-height: 200px;
	}

	.inspector-title {
		font-size: var(--text-body);
		margin: 0 0 var(--space-sm);
		word-break: break-word;
	}

	.meta-list {
		display: grid;
		grid-template-columns: auto 1fr;
		gap: var(--space-2xs) var(--space-sm);
		margin: 0 0 var(--space-md);
	}

	.meta-list dt {
		font-size: var(--text-micro);
		color: var(--gray-500);
	}

	.meta-list dd {
		margin: 0;
		font-size: var(--text-md);
		color: var(--black);
		word-break: break-all;
	}

	.inspector-actions {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-xs);
		padding-bottom: var(--space-md);
		border-bottom: var(--border-muted);
		margin-bottom: var(--space-sm);
	}

	.relation-list {
		list-style: none;
		display: flex;
		flex-direction: column;
		gap: var(--space-xs);
		max-height: 420px;
		overflow-y: auto;
	}

	.relation-item {
		border-left: var(--border-muted);
		padding-left: var(--space-xs);
	}

	.relation-head {
		display: flex;
		align-items: center;
		gap: var(--space-xs);
	}

	.relation-domain {
		font-size: var(--text-micro);
		color: var(--gray-500);
	}

	.relation-name {
		margin: 0.15rem 0 0;
		font-size: var(--text-md);
		color: var(--black);
	}

	.relation-target {
		margin: 0;
		color: var(--gray-500);
		word-break: break-all;
	}

	.relation-confidence {
		margin: 0.15rem 0 0;
		font-size: var(--text-micro);
		color: var(--gray-500);
	}

	.relation-guard {
		margin: 0.15rem 0 0;
		font-size: var(--text-micro);
		color: var(--gray-500);
		word-break: break-all;
	}

	.kind-note {
		display: block;
		color: var(--gray-500);
		font-size: var(--text-sm);
	}

	.structural-list {
		max-height: 300px;
	}

	.structural-controls {
		display: flex;
		align-items: center;
		gap: var(--space-xs);
		flex-wrap: wrap;
		margin-bottom: var(--space-xs);
	}

	.structural-controls .text-input {
		min-width: 0;
		height: 26px;
		font-size: var(--text-md);
	}

	.structural-hint {
		font-size: var(--text-sm);
		color: var(--gray-500);
		margin: 0 0 var(--space-xs);
	}

	.peer-actions {
		display: flex;
		gap: var(--space-xs);
		margin-top: 0.3rem;
	}

	@media (max-width: 1200px) {
		.inspector {
			min-height: auto;
		}
	}
</style>
