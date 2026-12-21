import { svelte } from '@sveltejs/vite-plugin-svelte';
import tailwindcss from '@tailwindcss/vite';
import { defineConfig } from 'vite';

// The build goes straight into the plugin's `ui/` folder, which `kinovna plugin-pack` bundles into the package.
// Relative paths (`base: './'`): the server serves the UI under a signed path.
export default defineConfig({
	base: './',
	plugins: [tailwindcss(), svelte()],
	build: {
		outDir: '../ui',
		emptyOutDir: true,
		// the isolated frame must not make network requests (CSP connect-src 'none'), the polyfill would make them
		modulePreload: false
	}
});
