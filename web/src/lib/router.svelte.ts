// A small router: the view and the open sheet live in the URL (History API),
// so back, reload and a shared link all work. Sheet = "detail" on a phone.
// The URL fragment is never read here: the enrol page reads it once and
// clears it (views/Enrol.svelte).

/**
 * Every screen is one file in web/src/screens/<id>.json: its address, its
 * line on the index page, the view that draws it, where the navigation lights
 * it (`under`), whether it needs no session (`open`), and its "Show me" policy
 * (`show`: allowed, refused, or own-rule for the pages whose path carries an
 * id). Adding a screen adds a file there and a view in views/; no shared web
 * list is edited. `order` sorts the index page. The server's list
 * (crates/flynnos-portal-api/src/show.rs) is checked against these files by a
 * test; it can not be built from them (the one-writer scan forbids build.rs).
 */
export interface ScreenDef {
  id: string;
  path: string;
  order: number;
  /** Not shown on the index page when absent (sign-in, an item, the index itself). */
  label?: string;
  hint?: string;
  /** The file in views/ (without .svelte) that draws it. */
  component: string;
  /** The navigation place that stays lit while this screen is open (when it has no menu entry of its own). */
  under?: string;
  /** The words in the top bar when the screen has no `label` (an item, All screens). */
  title?: string;
  /** Its entries in the side menu (lib/menu.ts): none, one, or a few (one screen, different starting queries). */
  menu?: MenuDef | MenuDef[];
  /** Reachable without a session. */
  open?: boolean;
  /** Draw the view again when a "Show me" moves this tab. */
  remount_on_show?: boolean;
  show: 'allowed' | 'refused' | 'own-rule';
}

/** One entry in the side menu, kept in the screen's own file. */
export interface MenuDef {
  /** Unique across the menu; the entry's `data-menu` and the key a saved order uses. */
  key: string;
  /** Defaults to the screen's label. */
  label?: string;
  /** A name in lib/Icon.svelte. */
  icon: string;
  /** main: the first five; more: the More group under them; foot: the bottom of the menu (Settings), not reordered. */
  group: 'main' | 'more' | 'foot';
  /** The default order inside the group. */
  order: number;
  /** A starting query, like `kind=task` (no leading `?`). */
  query?: string;
}

/** Every screen file. */
export const DEFS: ScreenDef[] = Object.values(
  import.meta.glob<ScreenDef>('../screens/*.json', { eager: true, import: 'default' }),
).sort((a, b) => a.order - b.order);

/** The id of a screen (a file name in web/src/screens). */
export type ViewId = string;

/** The definition of a screen, or undefined. */
export function screenOf(id: string | null): ScreenDef | undefined {
  return DEFS.find((d) => d.id === id);
}

export interface Screen {
  id: ViewId;
  label: string;
  hint: string;
  href: string;
}

/** Every screen worth landing on, in the files' `order`. */
export const SCREENS: Screen[] = DEFS.flatMap((d) =>
  d.label !== undefined ? [{ id: d.id, label: d.label, hint: d.hint ?? '', href: d.path }] : [],
);

export function isStartable(v: unknown): v is ViewId {
  return SCREENS.some((s) => s.id === v);
}

export function isOpenView(v: ViewId | null): boolean {
  return screenOf(v)?.open === true;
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
  return DEFS.find((d) => d.path === pathname)?.id ?? null;
}

/** What this history step keeps in history.state: the menu entry that opened it, and its query as it arrived. */
interface StepState {
  menu?: string;
  at?: string;
}

function stepOf(state: unknown): StepState {
  if (!state || typeof state !== 'object') return {};
  const { menu, at } = state as Record<string, unknown>;
  return {
    menu: typeof menu === 'string' && /^[a-z0-9-]{1,32}$/.test(menu) ? menu : undefined,
    at: typeof at === 'string' && at.length <= 2048 ? at : undefined,
  };
}

/**
 * Note the query this step arrived with, once: a screen may rewrite its
 * address in place later (Views adds its kind), and the lit menu entry
 * follows the arrival, also on Back and Forward.
 */
function keepArrival() {
  const step = stepOf(history.state);
  if (step.at !== undefined) return;
  const prior = history.state && typeof history.state === 'object' ? history.state : {};
  history.replaceState({ ...prior, at: location.search }, '', location.href);
}

function read() {
  keepArrival();
  const step = stepOf(history.state);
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
    /** The query this history step arrived with (Back and Forward included); a screen may rewrite the address since. */
    search: step.at ?? location.search,
    /** The menu entry picked for this step, or null (Tickets and Codex both open Views). */
    menu: step.menu ?? null,
  };
}

export const route = $state(read());

function sync() {
  const r = read();
  route.view = r.view;
  route.id = r.id;
  route.sheet = r.sheet;
  route.search = r.search;
  route.menu = r.menu;
}

export function hrefFor(view: ViewId, sheet: string | null = null, id: string | null = null): string {
  const d = screenOf(view);
  // ViewId is a plain string: a mistyped id fails loudly, never a silent link to Home
  if (!d) throw new Error(`no screen file for ${JSON.stringify(view)} in web/src/screens`);
  return d.path + (sheet ? `?sheet=${sheet}` : id ? `?id=${id}` : '');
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

/** Go to an address of ours that carries a query (a menu entry like `/views?kind=task`), remembering the entry picked. */
export function navigateHref(href: string, menu: string | null = null) {
  history.pushState(menu ? { menu } : null, '', href);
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
  history.replaceState(history.state, '', location.pathname);
  sync();
}

/** For <a href> links: plain left-clicks navigate in place. */
export function linkClick(e: MouseEvent, view: ViewId, sheet: string | null = null, id: string | null = null) {
  if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
  e.preventDefault();
  navigate(view, sheet, id);
}

addEventListener('popstate', sync);
