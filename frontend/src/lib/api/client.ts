/**
 * Typed API client built on openapi-fetch.
 * Paths, methods, params and bodies are checked against the generated
 * OpenAPI contract (schema.d.ts); success payloads are the bare backend
 * types, errors throw ApiError.
 */

import createClient from 'openapi-fetch';
import type { paths } from './schema';
import { withAuthHeader } from './auth';
import {
	ApiError,
	callWithError,
	fetchWithTimeout,
	type SymbolCandidate,
} from './error';

export { ApiError };
export type { SymbolCandidate };

/**
 * Base URL for the backend API.
 * Defaults to same-origin relative paths: the dev server proxies `/api` to the
 * backend, and in production the static build is served behind the reverse
 * proxy at the same origin.
 * Set VITE_API_BASE_URL only for cross-origin deployments (backend CORS
 * whitelist must then include the frontend origin).
 */
export const BASE_URL = import.meta.env.VITE_API_BASE_URL || '';

/**
 * Await an openapi-fetch call: throw ApiError on transport or backend
 * failure, otherwise return the bare success payload.
 */
export const call = callWithError;

export const client = createClient<paths>({
	baseUrl: BASE_URL,
	headers: { 'Content-Type': 'application/json' },
	fetch: (request: Request) => fetchWithTimeout(request),
});

// Attach the admission token when one is stored. Local loopback use stays
// token-free, so requests without a token keep their previous shape.
client.use({
	async onRequest({ request }) {
		const headers = withAuthHeader(request.headers);
		if (!headers.has('authorization')) return undefined;
		return new Request(request, { headers });
	},
});
