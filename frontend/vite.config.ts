import adapter from '@sveltejs/adapter-static';
import { sveltekit } from '@sveltejs/kit/vite';
import { defineConfig, type Plugin } from 'vite';

// SvelteKit hides its route announcer with a style attribute, which the Content
// Security Policy refuses. app.css carries the same rule instead.
const announcerStyle: Plugin = {
  name: 'jellytrack-announcer-style',
  enforce: 'pre',
  transform(code, id) {
    if (!/@sveltejs\/kit\/.*root\.svelte$/.test(id.replaceAll('\\', '/'))) return;
    const stripped = code.replace(/(id="svelte-announcer"[^>]*?)\s+style="[^"]*"/, '$1');
    if (stripped === code) this.error('SvelteKit announcer changed; review the CSP.');
    return { code: stripped, map: null };
  }
};

export default defineConfig({
  plugins: [announcerStyle, sveltekit({
    adapter: adapter({ pages: 'build', assets: 'build', fallback: 'index.html' }),
    csp: { mode: 'hash' }
  })],
  server: {
    proxy: {
      '/api': { target: 'http://127.0.0.1:8080', changeOrigin: false }
    }
  }
});
