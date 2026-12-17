// The FlynnOS service worker: an offline shell and nothing else. The build
// (vite.config.ts) fills in BUILD and FILES from the files it emitted and
// writes this as dist/sw.js, with the same list in dist/precache.json.
//
// What it does:
//   - install: caches the built shell (FILES) under a name that holds the
//     build id; it waits (no skipWaiting) until the page says SKIP_WAITING,
//     so an update shows "Update ready" and applies when the person taps it.
//   - navigations to app pages: network first, so a new build shows at once;
//     the cached index.html is used only when the network fails. After a
//     good answer it reads /build.json and, if that build id is not this
//     worker's, asks the browser to fetch the newer worker.
//   - hashed files and icons: from the cache.
//   - never touches /api/, /events, /trial/ or /approve/ (the browser handles
//     those, so no data is ever cached, the trial app is not intercepted, and
//     the approval page always runs under the page rules the server sends
//     for it, never a cached copy), and nothing that is not a same-origin GET.
/* global __PRECACHE__ */
const BUILD = '__BUILD_ID__';
const FILES = __PRECACHE__;
const PREFIX = 'flynnos-shell-';
const CACHE = PREFIX + BUILD;

const skipped = (p) =>
  p === '/api' ||
  p.startsWith('/api/') ||
  p === '/events' ||
  p === '/trial' ||
  p.startsWith('/trial/') ||
  p === '/approve' ||
  p.startsWith('/approve/');

self.addEventListener('install', (event) => {
  event.waitUntil(
    caches
      .open(CACHE)
      .then((c) => c.addAll(FILES.map((u) => new Request(u, { cache: 'reload' })))),
  );
});

self.addEventListener('message', (event) => {
  if (event.data && event.data.type === 'SKIP_WAITING') self.skipWaiting();
});

self.addEventListener('activate', (event) => {
  event.waitUntil(
    caches
      .keys()
      .then((names) =>
        Promise.all(
          names.filter((n) => n.startsWith(PREFIX) && n !== CACHE).map((n) => caches.delete(n)),
        ),
      ),
  );
});

async function page(event) {
  try {
    const res = await fetch('/index.html', { cache: 'no-store' });
    if (res.ok) {
      event.waitUntil(checkBuild());
      return res;
    }
  } catch {
    // offline: fall through to the cached shell
  }
  return (await caches.match('/index.html', { cacheName: CACHE })) ?? Response.error();
}

async function checkBuild() {
  try {
    const res = await fetch('/build.json', { cache: 'no-store' });
    const { build_id: id } = await res.json();
    if (typeof id === 'string' && id !== BUILD) await self.registration.update();
  } catch {
    // no answer: the page's own check will try again
  }
}

self.addEventListener('fetch', (event) => {
  const req = event.request;
  if (req.method !== 'GET') return;
  const url = new URL(req.url);
  if (url.origin !== self.location.origin || skipped(url.pathname)) return;

  if (req.mode === 'navigate') {
    // a path with a file extension is a file, not an app page
    if (/\.[A-Za-z0-9]+$/.test(url.pathname)) return;
    event.respondWith(page(event));
    return;
  }
  if (FILES.includes(url.pathname)) {
    event.respondWith(
      caches.match(req, { cacheName: CACHE }).then((hit) => hit ?? fetch(req)),
    );
  }
});
