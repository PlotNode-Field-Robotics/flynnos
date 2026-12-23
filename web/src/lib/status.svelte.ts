// What the app knows about the server, from real answers only. Every field
// starts "unknown" and changes only when the server (or the network) answers.

import { ApiFailure, BUILD_ID, getBuild, getJson } from './api';
import { clearHomeZone, setHomeZone } from './zone';

export type Reach = 'unknown' | 'up' | 'down';
export type Auth = 'checking' | 'signed_out' | 'signed_in' | 'unreachable';

export const status = $state({
  /** Did the last call to the server get an answer? */
  reach: 'unknown' as Reach,
  /** The daemon's version string, from /api/v1/build. */
  server: null as string | null,
  /** The web build id the server says is current. */
  webBuild: null as string | null,
  /** The server says this copy of the app is behind. */
  stale: false,
  /** A new service worker is installed and waiting. */
  workerWaiting: false,
  auth: 'checking' as Auth,
  /** The path (and query, never a fragment) the person wanted before sign-in. */
  returnTo: null as string | null,
  /** The newest ledger seq a notice carried (signed-in only). */
  lastSeq: null as number | null,
});

export const buildId = BUILD_ID;

// A screen holding something typed and not saved may put it aside here before
// a session that ended takes the screen away. A plain list: nothing reads it.
const holders: (() => void)[] = [];

/** Run `hold` just before the app drops to sign-in. Returns the removal. */
export function beforeSignedOut(hold: () => void): () => void {
  holders.push(hold);
  return () => {
    const at = holders.indexOf(hold);
    if (at >= 0) holders.splice(at, 1);
  };
}

/** The server says nobody is signed in. */
export function signedOutNow() {
  for (const hold of holders) hold();
  status.auth = 'signed_out';
  status.reach = 'up';
}

export async function checkBuild() {
  try {
    const b = await getBuild();
    status.reach = 'up';
    status.server = b.server;
    status.webBuild = b.web;
    status.stale = b.client_stale === true;
  } catch {
    status.reach = 'down';
  }
}

/**
 * Is anyone signed in? The security page's list is the cheapest route that
 * needs a session: 200 signed in, 401 not. 401 is a normal answer; anything
 * else is not, and only a 401 ends a session: a signed-in app stays signed in
 * (and mounted, with what was typed) while the server cannot be asked.
 */
export async function checkSession() {
  try {
    const s = await getJson<{ time_zone?: unknown }>('/auth/security');
    setHomeZone(s?.time_zone);
    status.auth = 'signed_in';
    status.reach = 'up';
  } catch (e) {
    if (e instanceof ApiFailure && e.status === 401) {
      signedOutNow();
      clearHomeZone();
    } else {
      if (status.auth !== 'signed_in') status.auth = 'unreachable';
      status.reach = 'down';
    }
  }
}

/** "Update ready": the server names a newer web build, or a new worker waits. */
export function updateReady(): boolean {
  return status.stale || status.workerWaiting;
}

let registration: ServiceWorkerRegistration | undefined;

/** Apply the update: let the waiting worker take over, then reload. */
export async function applyUpdate() {
  const waiting = registration?.waiting;
  if (waiting) {
    navigator.serviceWorker.addEventListener('controllerchange', () => location.reload(), {
      once: true,
    });
    waiting.postMessage({ type: 'SKIP_WAITING' });
    return;
  }
  location.reload();
}

/** Register the worker (offline shell) and watch for a waiting one. */
export async function startWorker() {
  if (!('serviceWorker' in navigator) || import.meta.env.DEV) return;
  try {
    registration = await navigator.serviceWorker.register('/sw.js', { scope: '/' });
  } catch {
    return; // no worker: the app works online, just not offline
  }
  const watch = (reg: ServiceWorkerRegistration) => {
    if (reg.waiting && navigator.serviceWorker.controller) status.workerWaiting = true;
    reg.addEventListener('updatefound', () => {
      const w = reg.installing;
      w?.addEventListener('statechange', () => {
        if (w.state === 'installed' && navigator.serviceWorker.controller) {
          status.workerWaiting = true;
        }
      });
    });
  };
  watch(registration);
}

/** Look again when the app comes back to the front, and every few minutes. */
export function startWatching() {
  const look = () => {
    void checkBuild();
    void registration?.update().catch(() => {});
  };
  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'visible') look();
  });
  addEventListener('online', look);
  addEventListener('offline', () => (status.reach = 'down'));
  setInterval(() => {
    if (document.visibilityState === 'visible') look();
  }, 5 * 60_000);
}
