/** Index statistics, incremental indexing and deletion endpoints. */

import { indexStats, resetIndexStats } from '../session';
import {
	asNumber,
	asRecord,
	asStringArray,
	queryNumber,
	type DomainHandler,
} from '../shared';
import type {
	BatchDeleteResponse,
	ClearIndexResponse,
	DeleteEntityResponse,
	DeleteFileResponse,
	IncrementalIndexResponse,
} from '../../../api/index';

export const handleIndexRequest: DomainHandler = (method, parts, request) => {
	if (parts[1] !== 'index') return undefined;
	const query = request?.query;
	const body = request?.body;

	if (method === 'GET' && parts[2] === 'stats') {
		return indexStats(queryNumber(query, 'project_id'));
	}

	if (method === 'POST' && parts[2] === 'incremental') {
		const record = asRecord(body);
		const projectId = asNumber(record.project_id) ?? 1;
		const filesIndexed = asStringArray(record.files_to_index).length;
		const filesRemoved = asStringArray(record.files_to_remove).length;
		const stats = indexStats(projectId).statistics;
		return {
			success: true,
			elapsed_ms: 420,
			files_indexed: filesIndexed,
			files_removed: filesRemoved,
			total_entities: stats.total_entities + filesIndexed * 4,
			total_vectors: stats.total_vectors + filesIndexed * 4,
		} as IncrementalIndexResponse;
	}

	if (method !== 'DELETE') return undefined;

	if (parts.length === 2) {
		const projectId = asNumber(asRecord(body).project_id) ?? 1;
		resetIndexStats(projectId);
		return {
			success: true,
			project_id: projectId,
			elapsed_ms: 120,
			message: `Index data cleared for project #${projectId}`,
			backends: [
				{ backend: 'vector', ok: true, detail: 'cleared' },
				{ backend: 'bm25', ok: true, detail: 'cleared' },
				{ backend: 'relations', ok: true, detail: 'cleared' },
			],
		} as ClearIndexResponse;
	}

	if (parts[2] === 'file') {
		const path = parts.slice(3).join('/');
		return {
			success: true,
			message: `File ${path} deleted from all backends`,
			file_path: path,
			vectors_deleted: 3,
			bm25_documents_deleted: 3,
			relations_deleted: 2,
			elapsed_ms: 12,
		} as DeleteFileResponse;
	}

	if (parts[2] === 'entity') {
		const entityId = Number(parts[3]);
		return {
			success: true,
			message: `Entity ${entityId} deleted from all backends`,
			entity_id: entityId,
			vectors_deleted: 1,
			bm25_documents_deleted: 1,
			relations_deleted: 1,
			elapsed_ms: 8,
		} as DeleteEntityResponse;
	}

	if (parts[2] === 'batch') {
		const record = asRecord(body);
		const files = asStringArray(record.file_paths);
		const entities = Array.isArray(record.entity_ids)
			? record.entity_ids.filter((id): id is number => typeof id === 'number')
			: [];
		return {
			success: true,
			files_deleted: files.length,
			entities_deleted: entities.length,
			errors: [],
			elapsed_ms: 14,
		} as BatchDeleteResponse;
	}

	return undefined;
};
