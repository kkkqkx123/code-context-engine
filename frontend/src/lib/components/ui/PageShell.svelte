<script lang="ts">
	import type { Snippet } from 'svelte';

	/**
	 * Standard page shell: the full-width `.page` block plus the shared
	 * centered `.container` (max-width, gutters). Every route wraps its
	 * content in this component instead of repeating the two wrapper divs.
	 * Both classes are global layout helpers defined in src/app.css.
	 */
	let { children }: { children: Snippet } = $props();
</script>

<div class="page">
	<div class="container">
		{@render children?.()}
	</div>
</div>
