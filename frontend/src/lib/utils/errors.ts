/**
 * Shared error handling utilities.
 *
 * All stores grade backend and transport failures through the helpers here
 * so banners, toasts, and machine-readable codes stay consistent. Domain
 * stores may attach extra details (e.g. symbol candidates) but must reuse
 * `errorCodeOf` for the code and `errorMessage` for the text.
 */

import { ApiError, type SymbolCandidate } from '#api/client';
import { t } from '$lib/i18n/locale.svelte';

/** Minimal structural view of a backend failure, without importing the client. */
interface FailureShape {
	message?: unknown;
	code?: unknown;
	status?: unknown;
	hint?: unknown;
	field?: unknown;
	details?: unknown;
	name?: unknown;
}

function asFailure(error: unknown): FailureShape | null {
	return typeof error === 'object' && error !== null
		? (error as FailureShape)
		: null;
}

/** Map an HTTP status to a stable machine-readable code. */
export function statusToErrorCode(status: number): string {
	if (status === 0) return 'NETWORK';
	if (status === 400) return 'INVALID_REQUEST';
	if (status === 401) return 'UNAUTHENTICATED';
	if (status === 403) return 'FORBIDDEN';
	if (status === 404) return 'ENTITY_NOT_FOUND';
	if (status === 408) return 'REQUEST_TIMEOUT';
	if (status === 409) return 'CONFLICT';
	if (status === 422) return 'INVALID_INPUT';
	if (status === 429) return 'BUDGET_EXHAUSTED';
	if (status === 501) return 'NOT_IMPLEMENTED';
	if (status === 502 || status === 503 || status === 504) {
		return 'SERVICE_UNAVAILABLE';
	}
	if (status >= 400 && status < 500) return 'INVALID_REQUEST';
	if (status >= 500) return 'INTERNAL_ERROR';
	return 'UNKNOWN';
}

/** Whether a status code represents a transient failure worth retrying. */
export function isRetryableStatus(status: number): boolean {
	return (
		status === 0 ||
		status === 408 ||
		status === 429 ||
		status === 502 ||
		status === 503 ||
		status === 504
	);
}

/** Whether a machine-readable code represents a transient failure. */
export function isRetryableCode(code: string): boolean {
	return (
		code === 'NETWORK' ||
		code === 'REQUEST_TIMEOUT' ||
		code === 'SERVICE_UNAVAILABLE' ||
		code === 'BUDGET_EXHAUSTED' ||
		code === 'STORAGE_ERROR'
	);
}

/**
 * Extract the most specific machine-readable code: backend error code first,
 * then the status-derived code, otherwise UNKNOWN.
 */
export function errorCodeOf(error: unknown): string {
	const failure = asFailure(error);
	const code = failure?.code;
	if (typeof code === 'string' && code.length > 0) return code;
	const status = failure?.status;
	if (typeof status === 'number') return statusToErrorCode(status);
	if (failure?.name === 'AbortError') return 'REQUEST_ABORTED';
	return 'UNKNOWN';
}

/** Structured failure surfaced to the UI: stable code, readable text and
 *  optional disambiguation candidates. Every page-level error uses this shape
 *  so codes and candidates are never flattened back into a plain string. */
export interface AppError {
	code: string;
	message: string;
	candidates: SymbolCandidate[];
	status: number | null;
	hint: string | null;
	field: string | null;
	details: unknown;
	retryable: boolean;
}

/** Build a structured error for client-side failures with no HTTP payload. */
export function createAppError(
	code: string,
	message: string,
	extra: Partial<Omit<AppError, 'code' | 'message'>> = {},
): AppError {
	return {
		code,
		message,
		candidates: extra.candidates ?? [],
		status: extra.status ?? null,
		hint: extra.hint ?? null,
		field: extra.field ?? null,
		details: extra.details,
		retryable: extra.retryable ?? isRetryableCode(code),
	};
}

/** Grade any thrown value into the shared structured error shape. */
export function toAppError(
	error: unknown,
	fallback = t('common.requestFailed'),
): AppError {
	const failure = asFailure(error);
	const candidates = error instanceof ApiError ? error.symbolCandidates() : [];
	const status = typeof failure?.status === 'number' ? failure.status : null;
	const code = errorCodeOf(error);
	const hint =
		typeof failure?.hint === 'string' && failure.hint.length > 0
			? failure.hint
			: null;
	const field =
		typeof failure?.field === 'string' && failure.field.length > 0
			? failure.field
			: null;
	return {
		code,
		message: errorMessage(error, fallback),
		candidates,
		status,
		hint,
		field,
		details: failure?.details,
		retryable:
			isRetryableCode(code) || (status !== null && isRetryableStatus(status)),
	};
}

/** Extract a readable message from an unknown thrown value. */
export function errorMessage(
	error: unknown,
	fallback = t('common.requestFailed'),
): string {
	const failure = asFailure(error);
	let message = '';
	if (typeof failure?.message === 'string' && failure.message.length > 0) {
		message = failure.message;
	} else if (error instanceof Error && error.message.length > 0) {
		message = error.message;
	} else if (typeof error === 'string' && error.length > 0) {
		message = error;
	}
	if (!message) return fallback;
	if (typeof failure?.status === 'number' && failure.status === 401) {
		return t('common.unauthorizedHint', { message });
	}
	return message;
}
