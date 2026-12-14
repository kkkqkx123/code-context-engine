/** Semantic, aggregated and entity search endpoints. */

import * as mockData from '../data';
import {
	asNumber,
	asRecord,
	asString,
	clampInt,
	type DomainHandler,
} from '../shared';
import type {
	EntitySearchResponse,
	EntitySearchResultItem,
	SearchResponse,
} from '../../../api/search';

export const handleSearchRequest: DomainHandler = (method, parts, request) => {
	if (method !== 'POST') return undefined;
	const body = request?.body;

	if (parts[1] === 'search') {
		if (parts.length === 2) return mockData.mockSearchResults as SearchResponse;
		if (parts[2] === 'aggregated') {
			return mockData.mockAggregatedSearchResults as SearchResponse;
		}
		return undefined;
	}

	if (parts[1] === 'entities' && parts[2] === 'search') {
		const record = asRecord(body);
		const kind = asString(record.kind_filter);
		const limit = clampInt(asNumber(record.limit), 50, 1, 100);
		const projectId = asNumber(record.project_id) ?? 1;
		const items: EntitySearchResultItem[] = mockData.mockEntitySearchResults
			.filter((item) => !kind || item.kind === kind)
			.slice(0, limit)
			.map((item) => ({ ...item, project_id: projectId }));
		return {
			success: true,
			items,
			total: items.length,
			elapsed_ms: 12,
		} as EntitySearchResponse;
	}

	return undefined;
};
