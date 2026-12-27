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
import {
	ERROR_CODES,
	fieldErrorFor,
	isRetryableCode,
	isRetryableStatus,
	statusToErrorCode,
} from './error-codes';

export {
	ERROR_CODES,
	fieldErrorFor,
	isRetryableCode,
	isRetryableStatus,
	statusToErrorCode,
};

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
	if (failure?.name === 'AbortError') return ERROR_CODES.REQUEST_ABORTED;
	return ERROR_CODES.UNKNOWN;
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

/**
 * Whether two structured errors describe the same failure. Polling stores use
 * this to avoid replacing an unchanged error object, which would re-announce
 * the alert on every poll tick.
 */
export function sameAppError(a: AppError | null, b: AppError | null): boolean {
	if (a === b) return true;
	if (!a || !b) return false;
	return (
		a.code === b.code &&
		a.message === b.message &&
		a.status === b.status &&
		a.hint === b.hint &&
		a.field === b.field
	);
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
