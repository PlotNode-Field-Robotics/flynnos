import { defineConfig, type Plugin } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { VitePWA } from 'vite-plugin-pwa';

// The build id: the commit CI built (short), or "dev". It is compiled into the
// app and written to dist/build.json, which the daemon reports from
// /api/v1/build, so a cached old app can tell it is behind.
const sha = process.env.GITHUB_SHA ?? '';
const buildId = process.env.BUILD_ID ?? (sha ? sha.slice(0, 12) : 'dev');
if (!/^[A-Za-z0-9._-]{1,64}$/.test(buildId)) {
  throw new Error('BUILD_ID must be 1 to 64 letters, digits, dot, dash or underscore');
}

function buildJson(): Plugin {
  return {
    name: 'flynnos-build-json',
    apply: 'build',
    generateBundle() {
      this.emitFile({
        type: 'asset',
        fileName: 'build.json',
        source: JSON.stringify({ build_id: buildId }) + '\n',
      });
    },
  };
}

export default defineConfig({
  define: { __BUILD_ID__: JSON.stringify(buildId) },
  build: {
    target: 'es2022',
    sourcemap: false,
    // nothing inlined: the CSP allows img-src data: but there is no need
    assetsInlineLimit: 0,
    cssCodeSplit: true,
    reportCompressedSize: false,
  },
  plugins: [
    svelte(),
    buildJson(),
    VitePWA({
      // main.ts registers the worker itself (no inline script under the CSP)
      injectRegister: false,
      registerType: 'prompt',
      manifest: {
        name: 'FlynnOS',
        short_name: 'FlynnOS',
        description: 'The FlynnOS Portal',
        start_url: '/',
        scope: '/',
        display: 'standalone',
        background_color: '#0E1014',
        theme_color: '#0E1014',
        icons: [
          { src: '/icon-192.png', sizes: '192x192', type: 'image/png' },
          { src: '/icon-512.png', sizes: '512x512', type: 'image/png' },
          { src: '/icon-512.png', sizes: '512x512', type: 'image/png', purpose: 'maskable' },
        ],
      },
      workbox: {
        // the app shell only; the API and the event stream are never cached
        globPatterns: ['**/*.{js,css,html,svg,png,webmanifest}'],
        globIgnores: ['build.json'],
        navigateFallback: '/index.html',
        navigateFallbackDenylist: [/^\/api\//, /^\/events/],
        cleanupOutdatedCaches: true,
        clientsClaim: false,
        skipWaiting: false,
      },
    }),
  ],
});
