/**
 * Request authentication helper shared by the typed client and the few
 * endpoints that cannot use openapi-fetch (for example Prometheus text export).
 */

import { authStore } from '../stores/auth.svelte';

/** Attach the stored admission token when the headers do not carry one. */
export function withAuthHeader(initial?: HeadersInit): Headers {
	const headers = new Headers(initial);
	const token = authStore.readStoredToken();
	if (token && !headers.has('authorization')) {
		headers.set('authorization', `Bearer ${token}`);
	}
	return headers;
}
