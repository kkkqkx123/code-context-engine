<script lang="ts">
	import EmptyState from '$lib/components/ui/EmptyState.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import Icon from '$lib/components/ui/Icon.svelte';
	import type {
		ClassInheritanceResponse,
		ClassImplementationsResponse,
	} from '$lib/api/entities';
	import EntityGraphView from '$lib/components/graph/EntityGraphView.svelte';
	import { t } from '$lib/i18n/locale.svelte';
	import {
		inheritanceFocusId,
		inheritanceToElements,
	} from '$lib/utils/entity-graph';

	interface Props {
		inheritance?: ClassInheritanceResponse | null;
		implementations?: ClassImplementationsResponse | null;
		focusId?: string | null;
		fallbackName?: string | null;
		onNavigate?: (id: string) => void;
	}

	let {
		inheritance = null,
		implementations = null,
		focusId = null,
		fallbackName = null,
		onNavigate = () => {},
	}: Props = $props();

	let elements = $derived(
		inheritanceToElements({
			inheritance,
			implementations,
			fallbackId: focusId,
			fallbackName,
		}),
	);
	let effectiveFocusId = $derived(
		focusId ??
			inheritanceFocusId({ inheritance, implementations, fallbackId: focusId }),
	);
	let viewMode = $state<'graph' | 'list'>('graph');

	let hasData = $derived(
		(inheritance?.base_classes?.length ?? 0) > 0 ||
			(inheritance?.derived_classes?.length ?? 0) > 0 ||
			(implementations?.implemented_interfaces?.length ?? 0) > 0 ||
			(implementations?.implementing_classes?.length ?? 0) > 0,
	);

	function handleItemKeydown(event: KeyboardEvent, id: string) {
		if (event.key === 'Enter' || event.key === ' ') {
			event.preventDefault();
			onNavigate(id);
		}
	}
</script>

<div class="inheritance-tree">
	{#if !hasData}
		<EmptyState padded message={t('entities.noInheritance')} />
	{:else}
		<div
			class="view-toggle"
			role="tablist"
			aria-label={t('entities.inheritanceMode')}
		>
			<Button
				variant="tab"
				active={viewMode === 'graph'}
				onclick={() => (viewMode = 'graph')}
			>
				{t('entities.graphTab')}
			</Button>
			<Button
				variant="tab"
				active={viewMode === 'list'}
				onclick={() => (viewMode = 'list')}
			>
				{t('entities.listTab')}
			</Button>
		</div>

		{#if viewMode === 'graph'}
			<EntityGraphView {elements} focusId={effectiveFocusId} {onNavigate} />
		{:else}
			{#if inheritance?.base_classes && inheritance.base_classes.length > 0}
				<div class="tree-section">
					<h3 class="eyebrow-title">{t('entities.baseClasses')}</h3>
					<div class="tree-list">
						{#each inheritance.base_classes as baseClass (baseClass.class_id)}
							<div
								class="tree-item"
								tabindex="0"
								role="button"
								onclick={() => onNavigate(baseClass.class_id)}
								onkeydown={(e) => handleItemKeydown(e, baseClass.class_id)}
							>
								<span class="item-icon"><Icon name="arrow-up" /></span>
								<span class="item-name">{baseClass.class_name}</span>
								<span class="item-location"
									>{baseClass.file_path.split('/').pop()}</span
								>
							</div>
						{/each}
					</div>
				</div>
			{/if}

			{#if inheritance?.derived_classes && inheritance.derived_classes.length > 0}
				<div class="tree-section">
					<h3 class="eyebrow-title">{t('entities.derivedClasses')}</h3>
					<div class="tree-list">
						{#each inheritance.derived_classes as derivedClass (derivedClass.class_id)}
							<div
								class="tree-item"
								tabindex="0"
								role="button"
								onclick={() => onNavigate(derivedClass.class_id)}
								onkeydown={(e) => handleItemKeydown(e, derivedClass.class_id)}
							>
								<span class="item-icon"><Icon name="arrow-down" /></span>
								<span class="item-name">{derivedClass.class_name}</span>
								<span class="item-location"
									>{derivedClass.file_path.split('/').pop()}</span
								>
							</div>
						{/each}
					</div>
				</div>
			{/if}

			{#if implementations?.implemented_interfaces && implementations.implemented_interfaces.length > 0}
				<div class="tree-section">
					<h3 class="eyebrow-title">{t('entities.implInterfaces')}</h3>
					<div class="tree-list">
						{#each implementations.implemented_interfaces as iface (iface.interface_id)}
							<div
								class="tree-item implementation"
								tabindex="0"
								role="button"
								onclick={() => onNavigate(iface.interface_id)}
								onkeydown={(e) => handleItemKeydown(e, iface.interface_id)}
							>
								<span class="item-icon"><Icon name="diamond" /></span>
								<span class="item-name">{iface.interface_name}</span>
								<span class="item-location"
									>{iface.file_path.split('/').pop()}</span
								>
							</div>
						{/each}
					</div>
				</div>
			{/if}

			{#if implementations?.implementing_classes && implementations.implementing_classes.length > 0}
				<div class="tree-section">
					<h3 class="eyebrow-title">{t('entities.implClasses')}</h3>
					<div class="tree-list">
						{#each implementations.implementing_classes as impl (impl.class_id)}
							<div
								class="tree-item implementation"
								tabindex="0"
								role="button"
								onclick={() => onNavigate(impl.class_id)}
								onkeydown={(e) => handleItemKeydown(e, impl.class_id)}
							>
								<span class="item-icon"><Icon name="diamond" /></span>
								<span class="item-name">{impl.class_name}</span>
								<span class="item-location"
									>{impl.file_path.split('/').pop()}</span
								>
							</div>
						{/each}
					</div>
				</div>
			{/if}
		{/if}
	{/if}
</div>

<style>
	.inheritance-tree {
		border: var(--border-muted);
		padding: var(--space-md);
	}

	.view-toggle {
		display: flex;
		margin-bottom: var(--space-md);
		border: var(--border-soft);
		width: fit-content;
	}

	.tree-section {
		margin-bottom: var(--space-xl);
	}

	.tree-section:last-child {
		margin-bottom: 0;
	}

	.tree-list {
		list-style: none;
		padding: 0;
		margin: 0;
		display: grid;
		gap: var(--space-xs);
	}

	.tree-item {
		padding: var(--space-sm) var(--space-md);
		border: var(--border-strong);
		border-left: var(--rail-section) solid transparent;
		cursor: pointer;
		transition:
			background-color var(--duration-fast),
			border-left-color var(--duration-fast);
		display: grid;
		grid-template-columns: auto 1fr auto;
		gap: var(--space-md);
		align-items: center;
	}

	.tree-item:hover {
		background-color: var(--gray-100);
		border-left-color: var(--accent);
	}

	.tree-item.implementation:hover {
		border-left-color: var(--black);
	}

	.item-icon {
		font-size: var(--text-body);
		color: var(--gray-600);
		width: 20px;
		text-align: center;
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
