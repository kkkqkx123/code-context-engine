/** Method dispatch across the preview mock domains. */

import { segments, type HttpMethod, type MockRequest } from './shared';
import { handleSystemRequest } from './domains/system';
import { handleLogRequest } from './domains/logs';
import { handleRetryRequest } from './domains/retry';
import { handleIndexRequest } from './domains/index';
import { handleGraphRequest } from './domains/graph';
import { handleEntityRequest } from './domains/entities';
import { handleProjectRequest } from './domains/projects';
import { handleToolRequest } from './domains/tools';
import { handleSearchRequest } from './domains/search';

const handlers = [
	handleSystemRequest,
	handleLogRequest,
	handleRetryRequest,
	handleIndexRequest,
	// Project subresources with dedicated handlers must run before the generic
	// project handler.
	handleGraphRequest,
	handleEntityRequest,
	handleProjectRequest,
	handleToolRequest,
	handleSearchRequest,
];

/** Returns `null` when no domain recognises the endpoint. */
export function routeRequest(
	method: HttpMethod,
	endpoint: string,
	request: MockRequest | undefined,
): unknown {
	const parts = segments(endpoint);
	for (const handler of handlers) {
		const data = handler(method, parts, request);
		if (data !== undefined) return data;
	}
	return null;
}
