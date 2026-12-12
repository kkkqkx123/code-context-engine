<script lang="ts">
	import type { Snippet } from 'svelte';
	import type { HTMLButtonAttributes } from 'svelte/elements';

	interface Props extends HTMLButtonAttributes {
		selected?: boolean;
		children?: Snippet;
	}

	let {
		selected = false,
		disabled = false,
		children,
		onclick,
		...rest
	}: Props = $props();
</script>

<button
	type="button"
	class="select-chip"
	class:active={selected}
	{disabled}
	aria-pressed={selected}
	{onclick}
	{...rest}
>
	{@render children?.()}
</button>
