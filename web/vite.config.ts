import { createHash } from 'node:crypto';
import { readFileSync, readdirSync, statSync, writeFileSync } from 'node:fs';
import { join, relative } from 'node:path';
import { defineConfig, type Plugin, type ResolvedConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';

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

// The offline shell: lists every file the build emitted (with a hash), writes
// that list as dist/precache.json and bakes it into dist/sw.js from
// sw/sw.template.js. No service-worker library: the worker is about 70 lines.
function shell(): Plugin {
  let config: ResolvedConfig;
  const NOT_PRECACHED = new Set(['sw.js', 'build.json', 'precache.json']);
  return {
    name: 'flynnos-shell',
    apply: 'build',
    configResolved(c) {
      config = c;
    },
    closeBundle() {
      const dist = join(config.root, config.build.outDir);
      const files: { url: string; hash: string }[] = [];
      const walk = (dir: string) => {
        for (const name of readdirSync(dir).sort()) {
          const p = join(dir, name);
          if (statSync(p).isDirectory()) walk(p);
          else {
            const rel = relative(dist, p).split('\\').join('/');
            if (NOT_PRECACHED.has(rel) || /\.(br|gz|map)$/.test(rel)) continue;
            const hash = createHash('sha256').update(readFileSync(p)).digest('base64url');
            files.push({ url: '/' + rel, hash: hash.slice(0, 16) });
          }
        }
      };
      walk(dist);
      if (!files.some((f) => f.url === '/index.html')) throw new Error('dist has no index.html');
      writeFileSync(
        join(dist, 'precache.json'),
        JSON.stringify({ build_id: buildId, files }, null, 1) + '\n',
      );
      const template = readFileSync(join(config.root, 'sw/sw.template.js'), 'utf8');
      // fill the two constants by their whole line (the file also names
      // __PRECACHE__ in a comment, which a plain replace would hit first)
      const sw = template
        .replace("const BUILD = '__BUILD_ID__';", () => `const BUILD = ${JSON.stringify(buildId)};`)
        .replace('const FILES = __PRECACHE__;', () => `const FILES = ${JSON.stringify(files.map((f) => f.url))};`);
      if (/__BUILD_ID__';|= __PRECACHE__/.test(sw)) throw new Error('sw.js placeholders not filled');
      writeFileSync(join(dist, 'sw.js'), sw);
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
    // the hashed files live under /_app/, which Caddy serves with its own
    // rules (immutable, and a missing file is a 404, never the app)
    assetsDir: '_app',
    cssCodeSplit: true,
    reportCompressedSize: false,
  },
  plugins: [svelte(), buildJson(), shell()],
});
