<script lang="ts">
	import type { Snippet } from 'svelte';
	import { t } from '$lib/i18n/locale.svelte';

	interface Props {
		leftWidth?: number;
		minLeftWidth?: number;
		minRightWidth?: number;
		left?: Snippet;
		right?: Snippet;
	}

	let {
		leftWidth = 50,
		minLeftWidth = 20,
		minRightWidth = 20,
		left,
		right,
	}: Props = $props();

	let container: HTMLDivElement | undefined = $state();
	let divider: HTMLDivElement | undefined = $state();
	let isDragging = $state(false);

	let maxLeftWidth = $derived(100 - minRightWidth);

	function applyWidth(percent: number) {
		leftWidth = Math.min(maxLeftWidth, Math.max(minLeftWidth, percent));
	}

	function onPointerDown(event: PointerEvent) {
		if (event.button !== 0) return;
		// Claim the gesture so text selection never follows the drag and the
		// pointer keeps reporting even when it leaves the divider bounds.
		event.preventDefault();
		isDragging = true;
		divider?.setPointerCapture(event.pointerId);
	}

	function onPointerMove(event: PointerEvent) {
		if (!isDragging || !container) return;

		const rect = container.getBoundingClientRect();
		applyWidth(((event.clientX - rect.left) / rect.width) * 100);
	}

	function onPointerUp(event: PointerEvent) {
		if (!isDragging) return;
		isDragging = false;
		if (divider?.hasPointerCapture(event.pointerId)) {
			divider.releasePointerCapture(event.pointerId);
		}
	}

	function onKeyDown(event: KeyboardEvent) {
		const step = event.shiftKey ? 10 : 2;
		if (event.key === 'ArrowLeft') applyWidth(leftWidth - step);
		else if (event.key === 'ArrowRight') applyWidth(leftWidth + step);
		else return;
		event.preventDefault();
	}
</script>

<div
	class="split-pane-container"
	class:dragging={isDragging}
	class:select-none={isDragging}
	bind:this={container}
>
	<div class="pane pane-left" style="width: {leftWidth}%;">
		{@render left?.()}
	</div>

	<!-- ARIA window-splitter: the divider is a focusable separator with a
	     current value, which this rule cannot see through its role name. -->
	<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
	<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
	<div
		class="split-divider"
		bind:this={divider}
		onpointerdown={onPointerDown}
		onpointermove={onPointerMove}
		onpointerup={onPointerUp}
		onpointercancel={onPointerUp}
		role="separator"
		aria-orientation="vertical"
		aria-label={t('common.resizePanels')}
		aria-valuenow={Math.round(leftWidth)}
		aria-valuemin={minLeftWidth}
		aria-valuemax={maxLeftWidth}
		tabindex="0"
		onkeydown={onKeyDown}
	>
		<div class="split-handle"></div>
	</div>

	<div class="pane pane-right" style="width: {100 - leftWidth}%;">
		{@render right?.()}
	</div>
</div>

<style>
	.split-pane-container {
		display: flex;
		width: 100%;
		height: 100%;
		position: relative;
	}

	/* Selection is suppressed for the duration of the gesture only; the class
	   travels with the container instead of mutating the document body. */
	.split-pane-container.dragging {
		cursor: col-resize;
	}

	.pane {
		height: 100%;
		overflow: auto;
	}

	.split-divider {
		width: 4px;
		background: var(--gray-200);
		cursor: col-resize;
		position: relative;
		transition: background-color var(--duration-fast);
		flex-shrink: 0;
		touch-action: none;
	}

	.split-divider:hover,
	.split-divider:focus-visible,
	.split-pane-container.dragging .split-divider {
		background: var(--accent);
	}

	.split-handle {
		position: absolute;
		top: 50%;
		left: 50%;
		transform: translate(-50%, -50%);
		width: 2px;
		height: var(--control-md);
		background: var(--gray-500);
		pointer-events: none;
	}

	.split-divider:hover .split-handle,
	.split-divider:focus-visible .split-handle,
	.split-pane-container.dragging .split-handle {
		background: var(--white);
	}
</style>
