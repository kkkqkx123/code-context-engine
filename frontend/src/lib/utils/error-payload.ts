/**
 * Backend error payload parsing shared by the API clients.
 *
 * The backend answers failures with either a flat error object or an envelope
 * shaped as `{ success: false, error: { code, message, details, field, hint } }`.
 * Both shapes collapse to the same fields here.
 */

export interface ErrorFields {
	code: string | null;
	message: string | null;
	details: unknown;
	field: string | null;
	hint: string | null;
}

export function asRecord(value: unknown): Record<string, unknown> | null {
	return typeof value === 'object' && value !== null
		? (value as Record<string, unknown>)
		: null;
}

export function nonEmptyString(value: unknown): string | null {
	return typeof value === 'string' && value.length > 0 ? value : null;
}

export function parseErrorFields(payload: unknown): ErrorFields {
	const body = asRecord(payload);
	const nested = asRecord(body?.error);
	const source = nested ?? body;
	return {
		code: nonEmptyString(source?.code),
		message: nonEmptyString(source?.message),
		details: source?.details,
		field: nonEmptyString(source?.field),
		hint: nonEmptyString(source?.hint),
	};
}
