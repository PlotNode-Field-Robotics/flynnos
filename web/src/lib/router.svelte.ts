// A small router: the view and the open sheet live in the URL (History API),
// so back, reload and a shared link all work. Sheet = "detail" on a phone.

export const VIEWS = ['home', 'search', 'capture', 'assets', 'more'] as const;
export type ViewId = (typeof VIEWS)[number];

const PATHS: Record<ViewId, string> = {
  home: '/',
  search: '/search',
  capture: '/capture',
  assets: '/assets',
  more: '/more',
};

function viewOf(pathname: string): ViewId | null {
  for (const v of VIEWS) if (PATHS[v] === pathname) return v;
  return null;
}

function read() {
  const sheet = new URLSearchParams(location.search).get('sheet');
  return { view: viewOf(location.pathname), sheet: sheet && /^[a-z-]{1,24}$/.test(sheet) ? sheet : null };
}

export const route = $state(read());

function sync() {
  const r = read();
  route.view = r.view;
  route.sheet = r.sheet;
}

export function hrefFor(view: ViewId, sheet: string | null = null): string {
  return PATHS[view] + (sheet ? `?sheet=${sheet}` : '');
}

export function navigate(view: ViewId, sheet: string | null = null) {
  history.pushState(null, '', hrefFor(view, sheet));
  sync();
}

/** Close the sheet: step back if we opened it, else just drop the query. */
export function closeSheet() {
  if (!route.sheet) return;
  history.replaceState(null, '', location.pathname);
  sync();
}

/** For <a href> links: plain left-clicks navigate in place. */
export function linkClick(e: MouseEvent, view: ViewId, sheet: string | null = null) {
  if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
  e.preventDefault();
  navigate(view, sheet);
}

addEventListener('popstate', sync);
