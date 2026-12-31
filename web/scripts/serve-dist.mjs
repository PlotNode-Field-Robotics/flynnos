// A local static server for dist/, used by the Playwright run (and by hand).
// It serves the built shell with the same security headers Caddy sends
// (deploy/caddy/Caddyfile.template), so a CSP violation shows up here first.
//
// It is also a stand-in for the daemon's three public answers, because the
// real daemon is not started for a shell test: /api/v1/health and
// /api/v1/build answer like the daemon does, every other /api/v1 path and
// /events answer 401 (sign-in is not built yet), exactly as flynnosd does.
//
//   node scripts/serve-dist.mjs [--port 4173]
import { createServer } from 'node:http';
import { createReadStream, existsSync, readFileSync, statSync } from 'node:fs';
import { extname, join, normalize } from 'node:path';

const dist = new URL('../dist/', import.meta.url).pathname;
const portArg = process.argv.indexOf('--port');
const port = portArg > 0 ? Number(process.argv[portArg + 1]) : 4173;

// The policy is read from the Caddyfile template, so the page rules the tests
// run under are the ones Caddy ships (one source, no copy to drift).
const template = readFileSync(
  new URL('../../deploy/caddy/Caddyfile.template', import.meta.url),
  'utf8',
);
const found = template.match(/^\s*header >?Content-Security-Policy "([^"]+)"$/m);
if (!found?.[1]?.includes("default-src 'none'")) {
  throw new Error('no Content-Security-Policy line found in deploy/caddy/Caddyfile.template');
}
export const CSP = found[1];

// The approval page's own, stricter rules (Portal stage 11): the line under
// `(approve_csp)` in the same template.
const approve = template.match(/^\(approve_csp\) \{\s*\n\s*header >?Content-Security-Policy "([^"]+)"$/m);
if (!approve?.[1]?.includes("worker-src 'none'")) {
  throw new Error('no (approve_csp) line found in deploy/caddy/Caddyfile.template');
}
export const APPROVE_CSP = approve[1];

const HEADERS = {
  'Content-Security-Policy': CSP,
  'X-Content-Type-Options': 'nosniff',
  'Referrer-Policy': 'no-referrer',
  'Permissions-Policy': 'camera=(), microphone=(), geolocation=(), payment=()',
  'Cross-Origin-Opener-Policy': 'same-origin',
};

const TYPES = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.json': 'application/json',
  '.webmanifest': 'application/manifest+json',
};

function buildId() {
  try {
    return JSON.parse(readFileSync(join(dist, 'build.json'), 'utf8')).build_id;
  } catch {
    return null;
  }
}

function json(res, status, body) {
  res.writeHead(status, {
    ...HEADERS,
    'Content-Type': 'application/json',
    'Cache-Control': 'no-store',
  });
  res.end(JSON.stringify(body));
}

const server = createServer((req, res) => {
  const url = new URL(req.url ?? '/', 'http://localhost');
  const p = url.pathname;

  if (p === '/api/v1/health') return json(res, 200, { ok: true, api: 1 });
  if (p === '/api/v1/build') {
    const web = buildId();
    const mine = req.headers['x-flynn-build'];
    return json(res, 200, {
      api: 1,
      server: 'test-stand-in',
      web,
      client_stale: web && typeof mine === 'string' ? web !== mine : null,
    });
  }
  // One synthetic file for the item-page download test. A browser download
  // cannot come from a mocked (page.route) answer, so e2e/mockapi.ts lets that
  // one request through to here. The real route is tested in Rust.
  if (p === `/api/v1/blob/${'2'.repeat(64)}`) {
    res.writeHead(200, {
      ...HEADERS,
      'Content-Type': 'application/octet-stream',
      'Content-Disposition': 'attachment; filename="parts list.zip"',
      'Content-Security-Policy': "default-src 'none'; sandbox",
      'Cache-Control': 'private, no-store',
    });
    return res.end('synthetic zip bytes');
  }
  // One synthetic loose picture with exactly the headers the daemon sends for a
  // loose file (flynnos-portal-api blob.rs, `stream`): e2e/loose-view.spec.ts
  // shows that an <img> still draws it in each browser.
  if (p === `/api/v1/owner/files/${'3'.repeat(64)}`) {
    const png = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=', 'base64');
    res.writeHead(200, {
      'Content-Type': 'application/octet-stream',
      'Content-Length': png.length,
      'Content-Disposition': 'attachment; filename="photo.png"',
      'X-Content-Type-Options': 'nosniff',
      'Content-Security-Policy': "default-src 'none'; sandbox",
      'Cache-Control': 'private, no-store',
      'Cross-Origin-Resource-Policy': 'same-origin',
      'Referrer-Policy': 'no-referrer',
    });
    return res.end(png);
  }
  if (p.startsWith('/api/v1') || p === '/events') return json(res, 401, { error: 'sign_in_required' });

  // the approval page (Portal stage 11): every path under /approve is the
  // app's shell under the page's own rules, never framed or cached (as Caddy
  // does); a record id has dots, so it must not reach the file-extension rule
  if (p === '/approve' || p.startsWith('/approve/')) {
    res.writeHead(200, {
      ...HEADERS,
      'Content-Security-Policy': APPROVE_CSP,
      'X-Frame-Options': 'DENY',
      'Content-Type': TYPES['.html'],
      'Cache-Control': 'no-store',
    });
    createReadStream(join(dist, 'index.html')).pipe(res);
    return;
  }

  // static files, as Caddy serves them (deploy/caddy/Caddyfile.template):
  // /_app/* is the build's hashed files, a missing one is a 404 and never the
  // app; elsewhere a missing path with no file extension is the app (a
  // client-side route) and a missing file is a 404
  let file = normalize(join(dist, p));
  if (!file.startsWith(dist)) return json(res, 400, { error: 'bad_path' });
  if (!existsSync(file) || statSync(file).isDirectory()) {
    if (p.startsWith('/_app/') || extname(p)) return json(res, 404, { error: 'not_found' });
    file = join(dist, 'index.html');
  }
  const ext = extname(file);
  const headers = { ...HEADERS, 'Content-Type': TYPES[ext] ?? 'application/octet-stream' };
  // the shell files are revalidated; hashed assets never change
  headers['Cache-Control'] = file.startsWith(join(dist, '_app') + '/')
    ? 'public, max-age=31536000, immutable'
    : 'no-cache';
  res.writeHead(200, headers);
  createReadStream(file).pipe(res);
});

server.listen(port, '127.0.0.1', () => {
  console.log(`serving ${dist} on http://127.0.0.1:${port}`);
});
