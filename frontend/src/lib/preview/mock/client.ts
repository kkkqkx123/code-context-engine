/**
 * Mock API Client - returns hardcoded data when the preview client is active.
 *
 * The client only owns delay, logging and the result envelope. Request routing
 * lives in `router.ts`; endpoint behaviour is split by resource domain under
 * `domains/`.
 */

import { mockDelay } from './data';
import { routeRequest } from './router';
import type { HttpMethod, MockRequest } from './shared';

async function respond<T>(
	method: HttpMethod,
	endpoint: string,
	request?: MockRequest,
): Promise<T> {
	await mockDelay();
	const data = routeRequest(method, endpoint, request);
	if (data === null) {
		console.warn(`[Mock] Unhandled ${method} endpoint: ${endpoint}`);
	}
	return (data ?? {}) as T;
}

export const mockClient = {
	get<T>(endpoint: string, request?: MockRequest): Promise<T> {
		return respond<T>('GET', endpoint, request);
	},

	post<T>(endpoint: string, request?: MockRequest): Promise<T> {
		return respond<T>('POST', endpoint, request);
	},

	put<T>(endpoint: string, request?: MockRequest): Promise<T> {
		return respond<T>('PUT', endpoint, request);
	},

	delete<T>(endpoint: string, request?: MockRequest): Promise<T> {
		return respond<T>('DELETE', endpoint, request);
	},
};
