// A small router: the view and the open sheet live in the URL (History API),
// so back, reload and a shared link all work. Sheet = "detail" on a phone.
// The URL fragment is never read here: the enrol page reads it once and
// clears it (views/Enrol.svelte).

/** The five places in the navigation. */
export const NAV_VIEWS = ['home', 'search', 'capture', 'assets', 'more'] as const;
export type NavView = (typeof NAV_VIEWS)[number];

/** Screens reachable without a session: nothing else is. */
export const OPEN_VIEWS = ['signin', 'enrol', 'ext-authorize'] as const;

export const VIEWS = [
  ...NAV_VIEWS,
  ...OPEN_VIEWS,
  'security',
  'changes',
  'work',
  'decisions',
  'loops',
  'github',
  'help',
  'item',
  'review',
  'views',
  'approve',
  'index',
] as const;
export type ViewId = (typeof VIEWS)[number];

const PATHS: Record<ViewId, string> = {
  home: '/',
  search: '/search',
  capture: '/capture',
  assets: '/assets',
  more: '/more',
  signin: '/signin',
  enrol: '/enrol',
  'ext-authorize': '/ext/authorize',
  security: '/security',
  changes: '/changes',
  work: '/work',
  loops: '/loops',
  decisions: '/decisions',
  github: '/github',
  help: '/help',
  item: '/i/<id>',
  review: '/review',
  views: '/views',
  approve: '/approve/<id>',
  index: '/index',
};

/**
 * What the index page shows for each screen, or null when the screen is not a
 * place to land (sign-in, an item needs an id, the index itself). A Record over
 * ViewId, so a new screen cannot be added to VIEWS without deciding here.
 */
const SCREEN_INFO: Record<ViewId, { label: string; hint: string } | null> = {
  home: { label: 'Home', hint: 'What changed and how things are' },
  search: { label: 'Search', hint: 'Find items on this device' },
  capture: { label: 'Capture', hint: 'Write something down, even offline' },
  assets: { label: 'Assets', hint: 'Your records' },
  more: { label: 'More', hint: 'Build, install and appearance' },
  security: { label: 'Security', hint: 'Passkeys, devices, agent tokens' },
  github: { label: 'GitHub', hint: 'Pull requests, runs and red branches' },
  views: { label: 'Views', hint: 'Items of one kind as a list or a table' },
  work: { label: 'Work', hint: 'Who is working on what, what waits on you' },
  loops: { label: 'Checkpoints and open loops', hint: 'Where each project stands and what is still owed' },
  decisions: { label: 'Decisions', hint: 'The decision register, read only' },
  help: { label: 'Help', hint: 'The pages that describe FlynnOS, read here' },
  changes: { label: 'Recent changes', hint: 'Who changed what, and undo a change' },
  review: { label: 'Review', hint: 'Unconfirmed guesses and proposals' },
  'ext-authorize': null,
  approve: null,
  signin: null,
  enrol: null,
  item: null,
  index: null,
};

export interface Screen {
  id: ViewId;
  label: string;
  hint: string;
  href: string;
}

/** Every screen worth landing on, in the router's own order. */
export const SCREENS: Screen[] = VIEWS.flatMap((id) => {
  const info = SCREEN_INFO[id];
  return info ? [{ id, ...info, href: PATHS[id] }] : [];
});

export function isStartable(v: unknown): v is ViewId {
  return SCREENS.some((s) => s.id === v);
}

export function isOpenView(v: ViewId | null): boolean {
  return v === 'signin' || v === 'enrol' || v === 'ext-authorize';
}

/** The one shape of a stable item address: /i/FT-21 (the id as the server shows it). */
const ITEM_PATH = /^\/i\/([A-Z]{1,3}-[0-9]{1,12})$/;

/** The id in an item path, or null (any other path, or a malformed id). */
export function itemIdOf(pathname: string): string | null {
  return ITEM_PATH.exec(pathname)?.[1] ?? null;
}

/**
 * The path this document was loaded at. The approval page must be a document
 * of its own (the server gives /approve/* stricter page rules and no worker),
 * so a page that reaches it in place (back, forward, after sign-in) reloads.
 */
export const LOADED_PATH = location.pathname;

/**
 * The paths that get the approval page's own rules: the same test as the
 * service worker's (web/sw/sw.template.js) and Caddy's `@approve` matcher
 * (`/approve` and everything under `/approve/`). No worker is registered
 * on them: the server sends `worker-src 'none'` there.
 */
export function isApprovePath(pathname: string): boolean {
  return pathname === '/approve' || pathname.startsWith('/approve/');
}

/** The approval page (Portal stage 11): /approve/<record id>. */
const APPROVE_PATH = /^\/approve\/([0-9a-f]{8}(?:\.[0-9a-f]{8}){3})$/;

/** The record id in an approval path, or null. */
export function approvalIdOf(pathname: string): string | null {
  return APPROVE_PATH.exec(pathname)?.[1] ?? null;
}

function viewOf(pathname: string): ViewId | null {
  if (pathname.startsWith('/i/')) return 'item';
  if (pathname.startsWith('/approve/')) return 'approve';
  for (const v of VIEWS) if (PATHS[v] === pathname) return v;
  return null;
}

function read() {
  const q = new URLSearchParams(location.search);
  const sheet = q.get('sheet');
  const qid = q.get('id');
  const view = viewOf(location.pathname);
  return {
    view,
    // an item page: the id in the path (null: not a valid id, the page says not found).
    // the approval page: the record id in the path (null: not valid, not found).
    // the decision register: F-58, D-90 in the query
    id:
      view === 'item'
        ? itemIdOf(location.pathname)
        : view === 'approve'
          ? approvalIdOf(location.pathname)
          : qid && /^[FD]-\d{1,6}$/.test(qid)
            ? qid
            : null,
    sheet: sheet && /^[a-z-]{1,24}$/.test(sheet) ? sheet : null,
  };
}

export const route = $state(read());

function sync() {
  const r = read();
  route.view = r.view;
  route.id = r.id;
  route.sheet = r.sheet;
}

export function hrefFor(view: ViewId, sheet: string | null = null, id: string | null = null): string {
  return PATHS[view] + (sheet ? `?sheet=${sheet}` : id ? `?id=${id}` : '');
}

/** The permanent address of an item. */
export function itemHref(id: string): string {
  return `/i/${id}`;
}

/** For <a href={itemHref(id)}> links: plain left-clicks open the item in place. */
export function openItem(e: MouseEvent, id: string) {
  if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
  e.preventDefault();
  history.pushState(null, '', itemHref(id));
  sync();
}

export function navigate(view: ViewId, sheet: string | null = null, id: string | null = null) {
  history.pushState(null, '', hrefFor(view, sheet, id));
  sync();
}

/** Go there without adding a history entry (a redirect, not a step). */
export function redirect(view: ViewId) {
  history.replaceState(null, '', hrefFor(view));
  sync();
}

/** Where the person was heading when sign-in was asked for (never a fragment). */
export function here(): string {
  return location.pathname + location.search;
}

/** Go to a path from `here()` if it is one of ours, else Home. */
export function goTo(path: string | null) {
  const view = path ? viewOf(path.split('?')[0] ?? '') : null;
  if (view && !isOpenView(view)) {
    history.replaceState(null, '', path);
    sync();
  } else redirect('home');
}

/** Close the sheet: step back if we opened it, else just drop the query. */
export function closeSheet() {
  if (!route.sheet) return;
  history.replaceState(null, '', location.pathname);
  sync();
}

/** For <a href> links: plain left-clicks navigate in place. */
export function linkClick(e: MouseEvent, view: ViewId, sheet: string | null = null, id: string | null = null) {
  if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
  e.preventDefault();
  navigate(view, sheet, id);
}

addEventListener('popstate', sync);
