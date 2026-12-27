/**
 * Global client error hook: keeps unexpected rendering/navigation failures in
 * the console for debugging while returning a stable message to the route
 * error page instead of leaking internals to the UI.
 */

export const handleError = ({ error, status }: { error: unknown; status: number }) => {
	console.error('[cce] unhandled client error', error);
	return {
		message: status === 404 ? 'Not Found' : 'Unexpected client error',
	};
};
