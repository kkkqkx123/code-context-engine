import { sveltekit } from '@sveltejs/kit/vite';
import { defineConfig, type Plugin } from 'vite';
import { fileURLToPath } from 'node:url';
import { visualizer } from 'rollup-plugin-visualizer';

export default defineConfig(({ mode }) => {
	const isProd = mode === 'production';
	// Preview mode swaps the API client to the mock-backed implementation.
	// The default resolution goes through the tsconfig paths to client.ts,
	// so mock code never enters the module graph of default builds.
	const isPreview = mode === 'preview';
	// Vite 8 merges SvelteKit's `kit.alias` after the root config, so the mock
	// binding must be prepended once SvelteKit has contributed its aliases.
	const previewClientPlugin: Plugin = {
		name: 'preview-api-client',
		config(config) {
			if (!isPreview) return;
			const current = config.resolve?.alias;
			const entries = Array.isArray(current)
				? current
				: current
					? Object.entries(current).map(([find, replacement]) => ({
							find,
							replacement,
						}))
					: [];
			config.resolve ??= {};
			config.resolve.alias = [
				{
					find: '#api/client',
					replacement: fileURLToPath(
						new URL('./src/lib/api/client.preview.ts', import.meta.url),
					),
				},
				...entries.filter((entry) => entry.find !== '#api/client'),
			];
		},
	};
	// The bundle report costs several seconds of build time (gzip + brotli
	// per chunk in generateBundle); opt in with ANALYZE=1 when auditing sizes.
	const analyze = process.env.ANALYZE === '1';

	return {
		plugins: [
			sveltekit(),
			previewClientPlugin,
			...(analyze
				? [
						visualizer({
							open: false,
							filename: 'stats.md',
							emitFile: true,
							gzipSize: true,
							brotliSize: true,
							template: 'markdown',
						}),
					]
				: []),
		],
		build: {
			sourcemap: !isProd,
			minify: isProd, // Use default minifier (esbuild for client, terser if needed)
		},
		server: {
			port: 3001,
			proxy: {
				'/api': {
					// Backend target for the dev proxy; override to test against a
					// remote backend, e.g. CCE_DEV_API_TARGET=http://10.0.0.5:9000
					target: process.env.CCE_DEV_API_TARGET ?? 'http://localhost:9000',
					changeOrigin: true,
				},
			},
		},
	};
});
