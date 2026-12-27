/**
 * Stable error codes, HTTP status mapping and retry classification.
 *
 * Kept free of framework and store imports so the same rules can be exercised
 * directly by Node tests and shared by every error consumer.
 */

export const ERROR_CODES = {
	INVALID_REQUEST: 'INVALID_REQUEST',
	INVALID_INPUT: 'INVALID_INPUT',
	UNAUTHENTICATED: 'UNAUTHENTICATED',
	FORBIDDEN: 'FORBIDDEN',
	NOT_FOUND: 'NOT_FOUND',
	CONFLICT: 'CONFLICT',
	RATE_LIMITED: 'RATE_LIMITED',
	REQUEST_TIMEOUT: 'REQUEST_TIMEOUT',
	REQUEST_ABORTED: 'REQUEST_ABORTED',
	NETWORK: 'NETWORK',
	NOT_IMPLEMENTED: 'NOT_IMPLEMENTED',
	SERVICE_UNAVAILABLE: 'SERVICE_UNAVAILABLE',
	INTERNAL_ERROR: 'INTERNAL_ERROR',
	UNKNOWN: 'UNKNOWN',
	STORAGE_ERROR: 'STORAGE_ERROR',
	BUDGET_EXHAUSTED: 'BUDGET_EXHAUSTED',
	AMBIGUOUS_SYMBOL: 'AMBIGUOUS_SYMBOL',
	WATCH_GATEWAY_SUPPLIED: 'WATCH_GATEWAY_SUPPLIED',
	TOOL_ERROR: 'TOOL_ERROR',
	PARTIAL_FAILURE: 'PARTIAL_FAILURE',
	NO_PATH: 'NO_PATH',
	LIMIT_EXCEEDED: 'LIMIT_EXCEEDED',
} as const;

export type KnownErrorCode =
	(typeof ERROR_CODES)[keyof typeof ERROR_CODES];

/** Backend error codes remain open-ended strings outside the known catalogue. */
export type ErrorCode = KnownErrorCode | (string & {});

/** Map an HTTP status to a stable machine-readable fallback code. */
export function statusToErrorCode(status: number): string {
	if (status === 0) return ERROR_CODES.NETWORK;
	if (status === 400) return ERROR_CODES.INVALID_REQUEST;
	if (status === 401) return ERROR_CODES.UNAUTHENTICATED;
	if (status === 403) return ERROR_CODES.FORBIDDEN;
	if (status === 404) return ERROR_CODES.NOT_FOUND;
	if (status === 408) return ERROR_CODES.REQUEST_TIMEOUT;
	if (status === 409) return ERROR_CODES.CONFLICT;
	if (status === 422) return ERROR_CODES.INVALID_INPUT;
	if (status === 429) return ERROR_CODES.RATE_LIMITED;
	if (status === 501) return ERROR_CODES.NOT_IMPLEMENTED;
	if (status === 502 || status === 503 || status === 504) {
		return ERROR_CODES.SERVICE_UNAVAILABLE;
	}
	if (status >= 400 && status < 500) return ERROR_CODES.INVALID_REQUEST;
	if (status >= 500) return ERROR_CODES.INTERNAL_ERROR;
	return ERROR_CODES.UNKNOWN;
}

/**
 * Whether an HTTP status code represents a transient failure worth retrying.
 *
 * Status 0 is deliberately excluded: it is not a real HTTP status but the
 * placeholder the transport layer uses for non-HTTP failures, which carry
 * distinct error codes (`NETWORK`, `REQUEST_TIMEOUT`, `REQUEST_ABORTED`,
 * `UNKNOWN`). Retryability for those is decided by the error code, so an
 * aborted or unknown failure is never mistaken for a transient one, while a
 * bare network failure still resolves to `NETWORK` via the status fallback and
 * stays retryable.
 */
export function isRetryableStatus(status: number): boolean {
	return (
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
		code === ERROR_CODES.NETWORK ||
		code === ERROR_CODES.REQUEST_TIMEOUT ||
		code === ERROR_CODES.SERVICE_UNAVAILABLE ||
		code === ERROR_CODES.RATE_LIMITED ||
		code === ERROR_CODES.STORAGE_ERROR
	);
}

interface FieldErrorShape {
	field?: unknown;
	message?: unknown;
}

/**
 * Return the error message when the failure is attached to one of the given
 * form field names, otherwise undefined so the caller can fall back to a
 * summary error.
 */
export function fieldErrorFor(
	error: unknown,
	...fields: string[]
): string | undefined {
	if (typeof error !== 'object' || error === null) return undefined;
	const shape = error as FieldErrorShape;
	if (typeof shape.field !== 'string' || shape.field.length === 0) {
		return undefined;
	}
	if (!fields.includes(shape.field)) return undefined;
	return typeof shape.message === 'string' && shape.message.length > 0
		? shape.message
		: undefined;
}
