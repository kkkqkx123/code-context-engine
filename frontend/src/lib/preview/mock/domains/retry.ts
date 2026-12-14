/** Retry queue and project dead-letter endpoints. */

import {
	recalcRetryStatus,
	retryDeadFor,
	retryStatusFor,
	session,
	setRetryDead,
} from '../session';
import {
	asRecord,
	asString,
	asStringArray,
	clone,
	queryNumber,
	type DomainHandler,
} from '../shared';
import type {
	DeadLetterActionResponse,
	DeadLetterListResponse,
	RetryQueueClearResponse,
	RetryQueueDeadClearResponse,
	RetryQueueProcessResponse,
} from '../../../api/dead-letters';

export function deadLetterList(projectId: number): DeadLetterListResponse {
	return {
		project_id: projectId,
		files: clone(session.deadLetters[projectId] ?? []),
	};
}

export function retryDeadLetters(
	projectId: number,
	body: unknown,
): DeadLetterActionResponse {
	const files = session.deadLetters[projectId] ?? [];
	const requested = new Set(asStringArray(asRecord(body).files));
	const targets =
		requested.size === 0
			? files
			: files.filter((file) => requested.has(file.file_path));
	if (targets.length === 0) {
		return {
			success: true,
			affected: 0,
			message: 'No dead-lettered files to retry',
		};
	}
	const removed = new Set(targets.map((file) => file.file_path));
	session.deadLetters[projectId] = files.filter(
		(file) => !removed.has(file.file_path),
	);
	return {
		success: true,
		affected: removed.size,
		message: `Retried ${removed.size} dead-lettered file(s)`,
	};
}

export function acknowledgeDeadLetter(
	projectId: number,
	body: unknown,
): DeadLetterActionResponse {
	const record = asRecord(body);
	const filePath = asString(record.file_path) ?? '';
	const module = asString(record.module);
	const files = session.deadLetters[projectId] ?? [];
	const target = files.find((file) => file.file_path === filePath);
	if (!target) {
		return {
			success: true,
			affected: 0,
			message: `No dead letters recorded for ${filePath || 'the requested file'}`,
		};
	}
	const modules = module
		? target.modules.filter((entry) => entry.module === module)
		: target.modules;
	for (const entry of modules) entry.acknowledged = true;
	const remaining = target.modules.filter((entry) => !entry.acknowledged);
	// Fully acknowledged files leave the list so the empty state is reachable.
	session.deadLetters[projectId] =
		remaining.length === 0
			? files.filter((file) => file.file_path !== filePath)
			: files;
	return {
		success: true,
		affected: remaining.length,
		message:
			remaining.length === 0
				? `Acknowledged all modules of ${filePath}`
				: `Acknowledged ${modules.length} module(s) of ${filePath}`,
	};
}

export const handleRetryRequest: DomainHandler = (method, parts, request) => {
	if (parts[1] !== 'retry-queue') return undefined;
	const query = request?.query;

	if (method === 'GET') {
		if (parts.length === 2) {
			return retryStatusFor(queryNumber(query, 'project_id'));
		}
		if (parts[2] === 'dead') {
			return retryDeadFor(queryNumber(query, 'project_id'));
		}
		return undefined;
	}

	if (method === 'POST' && parts[2] === 'process') {
		const projectId = queryNumber(query, 'project_id');
		const targets =
			projectId !== undefined
				? [projectId]
				: Object.keys(session.retryStatus).map(Number);
		let processed = 0;
		for (const id of targets) {
			const status = session.retryStatus[id];
			if (!status) continue;
			processed += status.pending_count;
			status.pending_count = 0;
			recalcRetryStatus(id);
		}
		return {
			processed,
			message:
				processed === 0
					? 'No pending queries to process'
					: `Processed ${processed} queued queries`,
		} as RetryQueueProcessResponse;
	}

	if (method === 'DELETE' && parts[2] === 'dead') {
		const projectId = queryNumber(query, 'project_id');
		const targets =
			projectId !== undefined
				? [projectId]
				: Object.keys(session.retryDead).map(Number);
		let cleared = 0;
		for (const id of targets) {
			cleared += session.retryDead[id]?.entries.length ?? 0;
			setRetryDead(id, []);
			if (session.retryStatus[id]) {
				session.retryStatus[id].dead_count = 0;
				recalcRetryStatus(id);
			}
		}
		return {
			cleared,
			message:
				cleared === 0
					? 'Dead list already empty'
					: `Cleared ${cleared} dead-lettered queries`,
		} as RetryQueueDeadClearResponse;
	}

	if (method === 'DELETE' && parts.length === 2) {
		const projectId = queryNumber(query, 'project_id');
		const targets =
			projectId !== undefined
				? [projectId]
				: Object.keys(session.retryStatus).map(Number);
		let cleared = 0;
		for (const id of targets) {
			const status = session.retryStatus[id];
			if (!status) continue;
			cleared += status.pending_count;
			status.pending_count = 0;
			recalcRetryStatus(id);
		}
		return {
			cleared,
			message:
				cleared === 0
					? 'Queue already empty'
					: `Cleared ${cleared} pending queries`,
		} as RetryQueueClearResponse;
	}

	return undefined;
};
