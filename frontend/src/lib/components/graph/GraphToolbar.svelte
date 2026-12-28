<script lang="ts">
	/**
	 * Graph viewport control strip.
	 *
	 * Mirrors the viewport affordances the reference graph tooling exposes
	 * (zoom in/out, fit, reset) and adds layout switching plus a node count
	 * readout so the user can tell how much of the graph is loaded.
	 */
	import type { GraphLayoutName } from './GraphCanvas.svelte';
	import Icon from '$lib/components/ui/Icon.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import { t } from '$lib/i18n/locale.svelte';

	interface Props {
		nodeCount?: number;
		edgeCount?: number;
		layout?: GraphLayoutName;
		loading?: boolean;
		onZoomIn?: () => void;
		onZoomOut?: () => void;
		onFit?: () => void;
		onReset?: () => void;
		onRelayout?: () => void;
		onLayoutChange?: (layout: GraphLayoutName) => void;
		onExportPng?: () => void;
		onExportViewport?: () => void;
	}

	let {
		nodeCount = 0,
		edgeCount = 0,
		layout = $bindable('cose-bilkent' as GraphLayoutName),
		loading = false,
		onZoomIn = () => {},
		onZoomOut = () => {},
		onFit = () => {},
		onReset = () => {},
		onRelayout = () => {},
		onLayoutChange = () => {},
		onExportPng = () => {},
		onExportViewport = () => {},
	}: Props = $props();

	const layouts: Array<{ value: GraphLayoutName; label: string }> = [
		{ value: 'cose-bilkent', label: t('graph.layoutForce') },
		{ value: 'cose', label: t('graph.layoutForceBasic') },
		{ value: 'breadthfirst', label: t('graph.layoutHierarchy') },
		{ value: 'concentric', label: t('graph.layoutConcentric') },
		{ value: 'grid', label: t('graph.layoutGrid') },
	];

	function handleLayoutChange(event: Event) {
		const value = (event.currentTarget as HTMLSelectElement)
			.value as GraphLayoutName;
		layout = value;
		onLayoutChange(value);
	}
</script>

<div class="graph-toolbar surface">
	<div class="toolbar-group">
		<Button
			variant="ghost"
			size="xs"
			onclick={onZoomOut}
			aria-label={t('graph.zoomOut')}
			title={t('graph.zoomOut')}
		>
			<Icon name="minus" />
		</Button>
		<Button
			variant="ghost"
			size="xs"
			onclick={onZoomIn}
			aria-label={t('graph.zoomIn')}
			title={t('graph.zoomIn')}
		>
			+
		</Button>
		<Button variant="ghost" size="xs" onclick={onFit} title={t('graph.fit')}>
			{t('graph.fitBtn')}
		</Button>
		<Button
			variant="ghost"
			size="xs"
			onclick={onReset}
			title={t('graph.resetView')}
		>
			{t('graph.resetBtn')}
		</Button>
	</div>

	<div class="toolbar-group">
		<label class="tool-label mono-label" for="graph-layout">
			{t('graph.layoutLabel')}
		</label>
		<select
			id="graph-layout"
			class="select"
			value={layout}
			onchange={handleLayoutChange}
		>
			{#each layouts as item (item.value)}
				<option value={item.value}>{item.label}</option>
			{/each}
		</select>
		<Button
			variant="ghost"
			size="xs"
			onclick={onRelayout}
			title={t('graph.rerunLayout')}
		>
			{t('graph.relayout')}
		</Button>
		<Button
			variant="ghost"
			size="xs"
			onclick={onExportPng}
			title={t('graph.exportPng')}
		>
			{t('graph.exportPngBtn')}
		</Button>
		<Button
			variant="ghost"
			size="xs"
			onclick={onExportViewport}
			title={t('graph.exportViewport')}
		>
			{t('graph.viewportPngBtn')}
		</Button>
	</div>

	<div class="toolbar-spacer"></div>

	<div class="toolbar-stats">
		{#if loading}
			<span class="stat loading mono-label">{t('graph.loadingStats')}</span>
		{:else}
			<span class="stat mono-label">
				<strong>{nodeCount}</strong>
				{t('graph.nodes')}
			</span>
			<span class="stat mono-label">
				<strong>{edgeCount}</strong>
				{t('graph.edges')}
			</span>
		{/if}
	</div>
</div>

<style>
	.graph-toolbar {
		display: flex;
		align-items: center;
		gap: var(--space-md);
		flex-wrap: wrap;
		padding: var(--space-xs) var(--space-sm);
		border-bottom: none;
		background: var(--white);
	}

	.toolbar-group {
		display: flex;
		align-items: center;
		gap: var(--space-xs);
	}

	.toolbar-spacer {
		flex: 1;
	}

	.tool-label {
		font-size: var(--text-xs);
		color: var(--gray-600);
	}

	.toolbar-stats {
		display: flex;
		gap: var(--space-sm);
	}

	.stat {
		font-size: var(--text-xs);
		color: var(--gray-500);
	}

	.stat strong {
		color: var(--black);
	}
</style>
