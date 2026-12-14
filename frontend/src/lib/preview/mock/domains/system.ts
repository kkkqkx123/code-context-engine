/** Health, storage, metrics, global config and Qdrant process endpoints. */

import * as mockData from '../data';
import { session } from '../session';
import {
	queryBoolean,
	queryNumber,
	queryString,
	type DomainHandler,
} from '../shared';
import type {
	Bm25HealthStatus,
	EmbeddingHealthStatus,
	HealthStatus,
	QdrantHealthStatus,
} from '../../../api/health';
import type {
	AggregatedMetric,
	CleanupMetricsResponse,
} from '../../../api/metrics';
import type { StorageStatusResponse } from '../../../api/storage';
import type {
	ConfigInfoResponse,
	ConfigReloadResponse,
	ConfigValidateResponse,
} from '../../../api/config';
import type {
	QdrantActionResponse,
	QdrantProcessStatus,
	QdrantProcessStatusResponse,
} from '../../../api/qdrant';

function qdrantAction(action: string | undefined): QdrantActionResponse {
	if (action === 'stop') {
		session.qdrantStatus = { type: 'Stopped' } as QdrantProcessStatus;
		return {
			success: true,
			message: 'Qdrant process stopped',
			status: session.qdrantStatus,
		};
	}
	session.qdrantStatus = { type: 'Running' } as QdrantProcessStatus;
	const label =
		action === 'start'
			? 'started'
			: action === 'restart'
				? 'restarted'
				: 'updated';
	return {
		success: true,
		message: `Qdrant process ${label} successfully`,
		status: session.qdrantStatus,
	};
}

export const handleSystemRequest: DomainHandler = (method, parts, request) => {
	const query = request?.query;

	if (method === 'GET') {
		if (parts[1] === 'health') {
			if (parts.length === 2) return mockData.mockHealthStatus as HealthStatus;
			if (parts[2] === 'qdrant') {
				return mockData.mockQdrantHealth as QdrantHealthStatus;
			}
			if (parts[2] === 'embedding') {
				return mockData.mockEmbeddingHealth as EmbeddingHealthStatus;
			}
			if (parts[2] === 'bm25') {
				return mockData.mockBm25Health as Bm25HealthStatus;
			}
			return undefined;
		}

		if (parts[1] === 'storage' && parts[2] === 'status') {
			return mockData.mockStorageStatus as StorageStatusResponse;
		}

		if (parts[1] === 'metrics') {
			if (parts[2] === 'json') return mockData.mockMetricsData;
			if (parts[2] === 'history') {
				const projectId = queryNumber(query, 'project_id');
				const metric = queryString(query, 'metric');
				const rows = session.metricsHistory.filter(
					(row) =>
						(projectId === undefined || row.project_id === projectId) &&
						(!metric || row.metric_name.includes(metric)),
				);
				return rows as AggregatedMetric[];
			}
			return undefined;
		}

		if (parts[1] === 'config') {
			if (parts.length === 2) {
				return {
					...mockData.mockConfigInfo,
					project_count: session.projects.length,
				} as ConfigInfoResponse;
			}
			if (parts[2] === 'validate') {
				return mockData.mockConfigValidation as ConfigValidateResponse;
			}
			return undefined;
		}

		if (
			parts[1] === 'qdrant' &&
			parts[2] === 'process' &&
			parts[3] === 'status'
		) {
			return {
				managed: session.qdrantManaged,
				status: session.qdrantStatus,
			} as QdrantProcessStatusResponse;
		}

		return undefined;
	}

	if (method === 'POST') {
		if (parts[1] === 'config' && parts[2] === 'reload') {
			const projectId = queryNumber(query, 'project_id');
			return {
				success: true,
				message:
					projectId === undefined
						? 'Global configuration reloaded'
						: `Configuration reloaded for project #${projectId}`,
			} as ConfigReloadResponse;
		}
		if (parts[1] === 'qdrant' && parts[2] === 'process') {
			return qdrantAction(parts[3]);
		}
		return undefined;
	}

	if (method === 'DELETE' && parts[1] === 'metrics' && parts[2] === 'cleanup') {
		const all = queryBoolean(query, 'all') === true;
		const before = queryString(query, 'before');
		let deleted = 0;
		session.metricsHistory = session.metricsHistory.filter((row) => {
			const drop = all || (before !== undefined && row.timestamp < before);
			if (drop) deleted += 1;
			return !drop;
		});
		return { success: true, deleted_count: deleted } as CleanupMetricsResponse;
	}

	return undefined;
};
