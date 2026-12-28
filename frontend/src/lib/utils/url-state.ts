/**
 * Address-bar helpers shared by the query surfaces.
 *
 * Pages describe the state they keep in the URL through these helpers instead
 * of calling `window.history` directly. Reads and writes are no-ops during
 * server-side evaluation, where `window` is unavailable.
 */

/** Current address-bar query string as a fresh, mutable parameter set. */
export function readSearchParams(): URLSearchParams {
	if (typeof window === 'undefined') return new URLSearchParams();
	return new URLSearchParams(window.location.search);
}

/** Read a single parameter from the address bar. */
export function readParam(name: string): string | null {
	return readSearchParams().get(name);
}

/**
 * Replace the current address-bar query string, preserving the pathname.
 * Passing an empty parameter set clears the query string.
 */
export function replaceSearchParams(params: URLSearchParams): void {
	if (typeof window === 'undefined') return;
	const query = params.toString();
	window.history.replaceState(
		null,
		'',
		`${window.location.pathname}${query ? `?${query}` : ''}`,
	);
}
