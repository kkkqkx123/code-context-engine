/**
 * Component-scoped project change subscription.
 *
 * Wraps the `$effect` + `onProjectChange` pairing so pages only declare the
 * handler. The subscription is created during component initialization and
 * torn down with the component, which removes the repeated boilerplate across
 * project-scoped views.
 */
import { onProjectChange } from '$lib/stores/project.svelte';

export function projectChangeEffect(
	handler: (projectId: number) => void,
): void {
	$effect(() => onProjectChange(handler));
}
