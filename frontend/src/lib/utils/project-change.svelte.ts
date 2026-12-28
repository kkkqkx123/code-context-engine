/**
 * Component-scoped project change subscription.
 *
 * Wraps the `$effect` + `onProjectChange` pairing so pages only declare the
 * handler. The subscription is created during component initialization and
 * torn down with the component, which removes the repeated boilerplate across
 * project-scoped views.
 */
import { onProjectChange, projectStore } from '$lib/stores/project.svelte';

export function projectChangeEffect(
	handler: (projectId: number) => void,
): void {
	$effect(() => onProjectChange(handler));
}

/**
 * Capture the current project generation before an async request and check it
 * after the response arrives. A request started for a previous project never
 * writes its result into the new project's view.
 */
export function isCurrentProjectGeneration(generation: number): boolean {
	return projectStore.isCurrentGeneration(generation);
}

export function projectGeneration(): number {
	return projectStore.generation;
}
