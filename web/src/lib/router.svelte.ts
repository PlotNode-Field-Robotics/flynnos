// A small router: the view and the open sheet live in the URL (History API),
// so back, reload and a shared link all work. Sheet = "detail" on a phone.
// The URL fragment is never read here: the enrol page reads it once and
// clears it (views/Enrol.svelte).

/** The five places in the navigation. */
export const NAV_VIEWS = ['home', 'search', 'capture', 'assets', 'more'] as const;
export type NavView = (typeof NAV_VIEWS)[number];

/** Screens reachable without a session: nothing else is. */
export const OPEN_VIEWS = ['signin', 'enrol'] as const;

export const VIEWS = [...NAV_VIEWS, ...OPEN_VIEWS, 'security', 'decisions'] as const;
export type ViewId = (typeof VIEWS)[number];

const PATHS: Record<ViewId, string> = {
  home: '/',
  search: '/search',
  capture: '/capture',
  assets: '/assets',
  more: '/more',
  signin: '/signin',
  enrol: '/enrol',
  security: '/security',
  decisions: '/decisions',
};

export function isOpenView(v: ViewId | null): boolean {
  return v === 'signin' || v === 'enrol';
}

function viewOf(pathname: string): ViewId | null {
  for (const v of VIEWS) if (PATHS[v] === pathname) return v;
  return null;
}

function read() {
  const q = new URLSearchParams(location.search);
  const sheet = q.get('sheet');
  const id = q.get('id');
  return {
    view: viewOf(location.pathname),
    sheet: sheet && /^[a-z-]{1,24}$/.test(sheet) ? sheet : null,
    // a record on a screen that opens one (the decision register): F-58, D-90
    id: id && /^[FD]-\d{1,6}$/.test(id) ? id : null,
  };
}

export const route = $state(read());

function sync() {
  const r = read();
  route.view = r.view;
  route.sheet = r.sheet;
  route.id = r.id;
}

export function hrefFor(view: ViewId, sheet: string | null = null, id: string | null = null): string {
  return PATHS[view] + (sheet ? `?sheet=${sheet}` : id ? `?id=${id}` : '');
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
