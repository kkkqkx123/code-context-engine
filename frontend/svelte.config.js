import adapter from '@sveltejs/adapter-static';
import { vitePreprocess } from '@sveltejs/vite-plugin-svelte';

/** @type {import('@sveltejs/kit').Config} */
const config = {
	preprocess: vitePreprocess(),
	kit: {
		adapter: adapter({ fallback: 'index.html' }),
		// Default API client binding, also used by tsconfig paths. Preview mode
		// prepends a higher-priority alias in vite.config.ts.
		alias: {
			'#api/client': 'src/lib/api/client',
		},
	},
	// Note: SvelteKit automatically sets compilerOptions.dev based on build mode
	// No need to manually configure it unless you have special requirements
};

export default config;
