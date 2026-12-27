// A small router: the view and the open sheet live in the URL (History API),
// so back, reload and a shared link all work. Sheet = "detail" on a phone.
// The URL fragment is never read here: the enrol page reads it once and
// clears it (views/Enrol.svelte).

import { splitWide } from './ticketSplit.svelte';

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
  /**
   * The screen the top bar's Back goes up to when there is no step to go back
   * to (a link opened straight into a sub-page). Defaults to `under` for a
   * screen with no menu entry of its own; a screen with neither is a top place.
   */
  up?: string;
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
  /** Its GEM page, when that is not the screen's own (`web-screen/<id>`). */
  help?: string;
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

/**
 * A screen reached only preset by a starting query (Views, through Tickets
 * and Codex): never a place of its own (FT-541 audit), so never a start page.
 */
function presetOnly(d: ScreenDef): boolean {
  const menu = d.menu === undefined ? [] : Array.isArray(d.menu) ? d.menu : [d.menu];
  return menu.length > 0 && menu.every((m) => !!m.query);
}

/** The screens a device may open on (Settings, Start page); a saved value outside them counts as Home. */
export const STARTABLE: Screen[] = SCREENS.filter((s) => !presetOnly(DEFS.find((d) => d.id === s.id)!));

export function isStartable(v: unknown): v is ViewId {
  return STARTABLE.some((s) => s.id === v);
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

/**
 * What this history step keeps in history.state: the menu entry that opened
 * it, its query as it arrived, and its place in this tab's in-app steps (`n`:
 * 0 is the first page the tab loaded; the top bar's Back and Forward read it).
 */
interface StepState {
  menu?: string;
  at?: string;
  n?: number;
}

function stepOf(state: unknown): StepState {
  if (!state || typeof state !== 'object') return {};
  const { menu, at, n } = state as Record<string, unknown>;
  return {
    menu: typeof menu === 'string' && /^[a-z0-9-]{1,32}$/.test(menu) ? menu : undefined,
    at: typeof at === 'string' && at.length <= 2048 ? at : undefined,
    n: typeof n === 'number' && Number.isInteger(n) && n >= 0 && n < 1e6 ? n : undefined,
  };
}

// ---- in-app steps (the top bar's Back and Forward) ----
//
// Each step this app adds carries its number `n` in history.state; the newest
// number this tab reached is kept for the tab (sessionStorage), so Forward
// knows whether a step lies ahead, also after a reload. A step from outside
// the app (a typed address, a link from elsewhere) starts again at 0.

const TOP_KEY = 'flynnos.steps.top';

function readTop(): number {
  try {
    const v = Number(sessionStorage.getItem(TOP_KEY));
    return Number.isInteger(v) && v >= 0 ? v : 0;
  } catch {
    return 0;
  }
}

function saveTop(v: number) {
  steps.top = v;
  try {
    sessionStorage.setItem(TOP_KEY, String(v));
  } catch {
    // storage is off: Forward is known for this page only
  }
}

export const steps = $state({ top: readTop() });

/** The step number of the entry on screen now (0 when this entry has none yet). */
function stepNow(): number {
  return stepOf(history.state).n ?? 0;
}

// ---- may this screen be left? ----
//
// A screen holding something typed and not saved registers a check here. It is
// asked before every step to another address: links and buttons (push) and
// Back, Forward or a swipe (popstate). Redirects (a sign-out) do not ask, and
// closing the tab is the screen's own `beforeunload`.

// a plain list: nothing on screen reads it
const guards: (() => boolean)[] = [];

/** Ask `may` before leaving; false keeps the screen. Returns the removal. */
export function guardLeave(may: () => boolean): () => void {
  guards.push(may);
  return () => {
    const at = guards.indexOf(may);
    if (at >= 0) guards.splice(at, 1);
  };
}

const mayLeave = () => guards.every((may) => may());

/** The address the screen on now was drawn for. */
let shownAt = '';
/** A declined Back is being stepped forward again: that popstate is not a move. */
let undoing = false;

function popped() {
  if (undoing) {
    undoing = false;
    return;
  }
  // the same address (a fragment, a repeated step) leaves nothing behind
  if (here() !== shownAt && !mayLeave()) {
    // step back to the entry that was on screen: history stays as it was, and
    // the browser restores its scroll
    const delta = route.n - stepNow();
    if (delta !== 0) {
      undoing = true;
      history.go(delta);
    } else history.pushState({ n: route.n }, '', shownAt);
    return;
  }
  sync();
}

/** Add a step to history, numbered one past the current one; anything ahead of it is gone. */
function push(state: { menu?: string } | null, url: string) {
  const to = new URL(url, location.href);
  if (to.pathname + to.search !== here() && !mayLeave()) return;
  const n = stepNow() + 1;
  const fresh = isNewScreen(url);
  history.pushState({ ...(state ?? {}), n }, '', url);
  saveTop(n);
  // after the push, so the step left behind keeps its position for Back
  if (fresh) toTop();
}

/**
 * Does `url` show another screen than the one on now? The same path with
 * another query is the same screen (a sheet, a picked row), except Views'
 * `kind` (Tickets, Codex). The Tickets split keeps its list where it is.
 */
function isNewScreen(url: string): boolean {
  const to = new URL(url, location.href);
  const split = (p: string) => p === '/views' || /^\/i\/FT-\d+$/.test(p);
  if (splitWide.current && split(location.pathname) && split(to.pathname)) return false;
  const kind = (q: string) => new URLSearchParams(q).get('kind');
  return to.pathname !== location.pathname || (to.pathname === '/views' && kind(to.search) !== kind(location.search));
}

function toTop() {
  scrollTo({ top: 0, left: 0, behavior: 'instant' });
}

/** Replace this step's address (and state), keeping its number. */
function replace(state: { menu?: string } | null, url: string) {
  history.replaceState({ ...(state ?? {}), n: stepNow() }, '', url);
}

/**
 * Keep a small choice with this history step, so Back and a reload find the
 * screen as it was left (FT-1677). A new step starts without it.
 */
export function keepInStep(key: 'look', value: number | null) {
  const prior = history.state && typeof history.state === 'object' ? history.state : {};
  history.replaceState({ ...prior, [key]: value }, '', location.href);
}

export function keptInStep(key: 'look'): unknown {
  return (history.state as Record<string, unknown> | null)?.[key];
}

/**
 * Note the query this step arrived with, once: a screen may rewrite its
 * address in place later (Views adds its kind), and the lit menu entry
 * follows the arrival, also on Back and Forward.
 */
function keepArrival() {
  const step = stepOf(history.state);
  if (step.n !== undefined && step.n > steps.top) saveTop(step.n);
  if (step.at !== undefined && step.n !== undefined) return;
  const prior = history.state && typeof history.state === 'object' ? history.state : {};
  // a step with no number came from outside the app: it starts the count again
  const n = step.n ?? 0;
  if (step.n === undefined) saveTop(n);
  history.replaceState({ ...prior, at: step.at ?? location.search, n }, '', location.href);
}

function read() {
  keepArrival();
  shownAt = here();
  const step = stepOf(history.state);
  const q = new URLSearchParams(location.search);
  const sheet = q.get('sheet');
  const qid = q.get('id');
  const view = viewOf(location.pathname);
  return {
    view,
    // an item page: the id in the path (null: not a valid id, the page says not found).
    // the approval page: the record id in the path (null: not valid, not found).
    // the decision register: F-58, D-90 in the query; Notes: NT-12 (FT-863)
    id:
      view === 'item'
        ? itemIdOf(location.pathname)
        : view === 'approve'
          ? approvalIdOf(location.pathname)
          : view === 'notes'
            ? qid && /^NT-\d{1,12}$/.test(qid)
              ? qid
              : null
            : qid && /^[FD]-\d{1,6}$/.test(qid)
              ? qid
              : null,
    sheet: sheet && /^[a-z-]{1,24}$/.test(sheet) ? sheet : null,
    /** The query this history step arrived with (Back and Forward included); a screen may rewrite the address since. */
    search: step.at ?? location.search,
    /** The menu entry picked for this step, or null (Tickets and Codex both open Views). */
    menu: step.menu ?? null,
    /** This step's place among the tab's in-app steps (0: nothing of ours to go back to). */
    n: step.n ?? 0,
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
  route.n = r.n;
}

export function hrefFor(view: ViewId, sheet: string | null = null, id: string | null = null): string {
  const d = screenOf(view);
  // ViewId is a plain string: a mistyped id fails loudly, never a silent link to Home
  if (!d) throw new Error(`no screen file for ${JSON.stringify(view)} in web/src/screens`);
  return d.path + (sheet ? `?sheet=${sheet}` : id ? `?id=${id}` : '');
}

/** The permanent address of an item; a device (DV-n) opens on the Devices screen. */
export function itemHref(id: string): string {
  return /^DV-\d{1,12}$/.test(id) ? `/devices?d=${id}` : `/i/${id}`;
}

/** For <a href={itemHref(id)}> links: plain left-clicks open the item in place. */
export function openItem(e: MouseEvent, id: string) {
  if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
  e.preventDefault();
  push(null, itemHref(id));
  sync();
}

/** The screen where an item of this id is worked on, when it is not the item page: notes, decisions. */
export function homeOf(id: string): { view: 'notes' | 'decisions'; label: string } | null {
  if (/^NT-\d{1,12}$/.test(id)) return { view: 'notes', label: 'Notes' };
  if (/^[FD]-\d{1,6}$/.test(id)) return { view: 'decisions', label: 'Decisions' };
  return null;
}

export function navigate(view: ViewId, sheet: string | null = null, id: string | null = null) {
  push(null, hrefFor(view, sheet, id));
  sync();
}

/** Go to an address of ours that carries a query (a menu entry like `/views?kind=task`), remembering the entry picked. */
export function navigateHref(href: string, menu: string | null = null) {
  push(menu ? { menu } : null, href);
  sync();
}

/** Add a step for the address on screen now (a move that replaces the next entry keeps this place behind it). */
export function pushHere() {
  push(history.state && typeof history.state === 'object' ? (history.state as { menu?: string }) : null, location.href);
}

/** The screen the top bar's Back goes up to on a sub-page, or null on a top place. */
export function upOf(view: ViewId | null): ViewId | null {
  const d = screenOf(view);
  if (!d) return null;
  if (d.up) return d.up;
  const own = d.menu !== undefined && (!Array.isArray(d.menu) || d.menu.length > 0);
  return !own && d.under ? d.under : null;
}

/** Is there an in-app step behind this one? */
export function canGoBack(): boolean {
  return route.n > 0;
}

/** Is there an in-app step ahead of this one? */
export function canGoForward(): boolean {
  return route.n < steps.top;
}

/**
 * Where a sub-page's Back goes up to, as an address and the menu entry to
 * light: an item goes to its list (a Codex article to Codex, anything else to
 * Tickets), Categories to Tickets, any other sub-page to the screen named in its `up`.
 */
export function upTarget(): { href: string; menu: string | null } | null {
  // a note or a decision opened here goes up to its own screen, not to Tickets
  const home = route.view === 'item' && route.id ? homeOf(route.id) : null;
  if (home) return { href: hrefFor(home.view), menu: null };
  const up = upOf(route.view);
  if (!up) return null;
  // Categories is reached from Tickets and goes back up to it
  // a Codex article goes up to the Codex landing (FT-1030)
  if (route.view === 'item' && route.id?.startsWith('CDX-') && screenOf('codex')) return { href: hrefFor('codex'), menu: 'codex' };
  if (route.view === 'item' || route.view === 'categories') {
    const key = 'tickets';
    const defs = screenOf(up)?.menu;
    const m = (Array.isArray(defs) ? defs : defs ? [defs] : []).find((d) => d.key === key);
    if (m) return { href: hrefFor(up) + (m.query ? `?${m.query}` : ''), menu: key };
  }
  return { href: hrefFor(up), menu: null };
}

/**
 * The top bar's Back (FT-541 audit 2): only on a sub-page (an item, Profile,
 * Notifications). It returns to the step before when there is one (the list
 * the item was opened from), else goes up a level.
 */
export function goBack() {
  if (canGoBack()) {
    history.back();
    return;
  }
  const up = upTarget();
  if (up) {
    // up a level replaces this entry, the way Home Assistant's arrow does: Back again does not return here
    replace(up.menu ? { menu: up.menu } : null, up.href);
    sync();
    toTop();
  }
}

export function goForward() {
  if (canGoForward()) history.forward();
}

/** Go there without adding a history entry (a redirect, not a step). */
export function redirect(view: ViewId) {
  replace(null, hrefFor(view));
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
    replace(null, path!);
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

/**
 * One handler for every link to a screen of ours that has none of its own
 * (Work's rows, a board card, a link in a text): it opens in place, so the
 * step is numbered (Back returns to this screen) and nothing reloads, also
 * offline. It runs after the link's own handlers and leaves alone what they
 * took. Left to the browser: new tabs and downloads, fragments, the same path
 * (a screen may read its address only once), the session-less screens and the
 * approval page (it must be a document of its own), and a page that objects to
 * being left (the browser then asks).
 */
function appLink(e: MouseEvent) {
  if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
  const a = e.target instanceof Element ? e.target.closest('a[href]') : null;
  if (!(a instanceof HTMLAnchorElement) || a.hasAttribute('download') || (a.target && a.target !== '_self')) return;
  if (a.origin !== location.origin || a.hash || a.pathname === location.pathname) return;
  const to = viewOf(a.pathname);
  if (!to || isOpenView(to) || isApprovePath(a.pathname) || isApprovePath(LOADED_PATH)) return;
  // a ticket beside its list: the list stays mounted and would not read a new query
  if (to === 'views' && route.view === 'item') return;
  if (!dispatchEvent(new Event('beforeunload', { cancelable: true }))) return;
  e.preventDefault();
  // a plain link to a device's record goes to the device, like itemHref
  const id = itemIdOf(a.pathname);
  push(null, id?.startsWith('DV-') ? itemHref(id) : a.pathname + a.search);
  sync();
}

addEventListener('popstate', popped);
addEventListener('click', appLink);
