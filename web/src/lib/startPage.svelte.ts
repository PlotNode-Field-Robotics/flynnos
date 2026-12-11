// The start page: which screen this device opens on, kept on this device only
// (localStorage, one key, no server), like Appearance. Home is the default.
// The choices are the router's own list of screens (router.svelte.ts).

import { isStartable, redirect, route, type ViewId } from './router.svelte';

export const START_KEY = 'flynnos.start';

function read(): ViewId {
  try {
    const raw = JSON.parse(localStorage.getItem(START_KEY) ?? 'null');
    if (raw && typeof raw === 'object' && isStartable(raw.view)) return raw.view;
  } catch {
    // unreadable: the default
  }
  return 'home';
}

export const start = $state<{ view: ViewId }>({ view: read() });

export function setStart(view: ViewId) {
  if (!isStartable(view)) return;
  start.view = view;
  try {
    localStorage.setItem(START_KEY, JSON.stringify({ v: 1, view }));
  } catch {
    // storage is off: the choice lasts until the page closes
  }
}

let applied = false;

/**
 * Once per page load, after sign-in: if the person landed on the bare Home
 * address and chose another start page, go there (no history entry). Tapping
 * Home later is never redirected.
 */
export function applyStart() {
  if (applied) return;
  applied = true;
  if (route.view === 'home' && start.view !== 'home' && location.pathname === '/' && !location.search) {
    redirect(start.view);
  }
}
