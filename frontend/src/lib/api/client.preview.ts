/**
 * Preview API client: same call surface as the real client (`client` with
 * GET/POST/PUT/DELETE plus `call`/`ApiError`/`BASE_URL`), but loosely typed.
 *
 * This module is only referenced in preview builds: the Vite config aliases
 * `#api/client` to this file when `--mode preview` is used, so in default
 * builds neither this file nor the mock payloads it pulls in ever enter the
 * module graph.
 *
 * In mock mode (`VITE_USE_MOCK=true`) requests are answered from the static
 * payloads in `../preview/mock`; otherwise they delegate to the real
 * openapi-fetch client.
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
import { isMockMode, mockDelay } from '../preview/mock/data';
import { mockClient } from '../preview/mock/client';

export { ApiError };
export type { SymbolCandidate };

export const BASE_URL =
	import.meta.env.VITE_API_BASE_URL || 'http://localhost:9000';

if (import.meta.env.MODE === 'preview' && !isMockMode) {
	// Preview build without mock data enabled: requests would fall through to
	// the real backend, which is almost always a misconfigured .env.
	console.warn(
		'[preview] VITE_USE_MOCK is not "true" — falling back to the real backend. Did you forget .env.preview?',
	);
}

/**
 * Await an openapi-fetch call: throw ApiError on transport or backend
 * failure, otherwise return the bare success payload.
 */
export const call = callWithError;

const realClient = createClient<paths>({
	baseUrl: BASE_URL,
	headers: { 'Content-Type': 'application/json' },
	fetch: (request: Request) => fetchWithTimeout(request),
});

// Mirror the main app: attach the admission token when one is stored, so
// non-mock runs against a protected backend behave identically.
realClient.use({
	async onRequest({ request }) {
		const headers = withAuthHeader(request.headers);
		if (!headers.has('authorization')) return undefined;
		return new Request(request, { headers });
	},
});

interface CallOptions {
	params?: {
		path?: Record<string, string | number>;
		query?: Record<string, unknown>;
	};
	body?: unknown;
}

/** Fill a `{param}` path template with concrete values. */
function concretePath(
	template: string,
	pathParams?: Record<string, string | number>,
): string {
	let out = template;
	for (const [key, value] of Object.entries(pathParams ?? {})) {
		out = out.replace(`{${key}}`, encodeURIComponent(String(value)));
	}
	return out;
}

/** Result envelope shared by every method; `response` mirrors the real client. */
interface ClientResult {
	data?: unknown;
	error?: unknown;
	response?: Response;
}

/**
 * Dispatch one call: mock data in mock mode, real backend otherwise.
 * Mock handlers receive the query object (project scope, seeds, pagination)
 * and the request body so preview results react to the same inputs.
 */
async function dispatch(
	method: 'GET' | 'POST' | 'PUT' | 'DELETE',
	path: string,
	opts?: CallOptions,
): Promise<ClientResult> {
	const real = (
		realClient as unknown as Record<
			string,
			(p: string, o?: object) => Promise<unknown>
		>
	)[method];
	if (!isMockMode) {
		return (await real(path, opts ?? {})) as ClientResult;
	}
	await mockDelay();
	const endpoint = concretePath(path, opts?.params?.path);
	const mock = mockClient as unknown as Record<
		string,
		(
			e: string,
			r?: { query?: Record<string, unknown>; body?: unknown },
		) => Promise<unknown>
	>;
	const handler = mock[method.toLowerCase()] ?? mock.get;
	const data = await handler.call(mockClient, endpoint, {
		query: opts?.params?.query,
		body: opts?.body,
	});
	return { data };
}

/**
 * Expose the same typed surface as the real openapi-fetch client so API
 * modules keep their generated request/response types under the preview
 * tsconfig. Calls are still dispatched through the mock-aware runtime above.
 */
export const client = {
	GET: (path: string, opts?: CallOptions): Promise<ClientResult> =>
		dispatch('GET', path, opts),
	POST: (path: string, opts?: CallOptions): Promise<ClientResult> =>
		dispatch('POST', path, opts),
	PUT: (path: string, opts?: CallOptions): Promise<ClientResult> =>
		dispatch('PUT', path, opts),
	DELETE: (path: string, opts?: CallOptions): Promise<ClientResult> =>
		dispatch('DELETE', path, opts),
} as unknown as typeof realClient;
