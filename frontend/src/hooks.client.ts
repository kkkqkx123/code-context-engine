/**
 * Global client error hook: keeps unexpected rendering/navigation failures in
 * the console for debugging while returning a stable message to the route
 * error page instead of leaking internals to the UI.
 */

import { t } from '$lib/i18n/locale.svelte';
import { authStore } from '$lib/stores/auth.svelte';
import { setUnauthorizedHandler } from '$lib/api/error';

// A rejected admission token must stop being sent on later requests. The auth
// store cannot be imported from the transport module without inverting the
// layering, so the handler is injected here at the client entry point.
setUnauthorizedHandler(() => {
	authStore.clearRejectedToken();
});

export const handleError = ({
	error,
	status,
}: {
	error: unknown;
	status: number;
}) => {
	console.error('[cce] unhandled client error', error);
	return {
		message: status === 404 ? t('error.notFound') : t('error.unexpectedClient'),
	};
};
