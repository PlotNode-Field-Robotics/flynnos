// The shell's own state (FT-541): how the side menu sits (Profile: docked,
// auto or hidden), whether it is open wide or a narrow icon rail on a big
// screen, whether the drawer is open, which menu entry was picked last (so
// Tickets stays lit, not Views, when both open the same screen), and the
// menu's own order and hidden entries (edit mode).
//
// All of it is kept on this device (localStorage), like Appearance: the
// server has no route for per-person settings yet. When it gets one, the menu
// order moves there so it follows Flynn across devices.

import { MENU, type MenuEntry } from './menu';

/** Below this width the side menu is a drawer that slides out over the page. */
export const DRAWER_BELOW = 870;
/** In auto, the menu is open wide from this width and a rail below it. */
export const AUTO_WIDE = 1280;

export const SIDEBAR_KEY = 'flynnos.sidebar';
export const MENU_KEY = 'flynnos.menu';

export type SidebarMode = 'open' | 'rail';
/** docked: at the left from 870 px (open or a rail, by the menu button); auto: open on a wide screen, a rail on a mid one; hidden: always a drawer. */
export type SidebarLayout = 'docked' | 'auto' | 'hidden';

export const LAYOUTS: { id: SidebarLayout; name: string; note: string }[] = [
  { id: 'docked', name: 'Docked', note: 'At the left on a big screen; the menu button makes it narrow.' },
  { id: 'auto', name: 'Auto', note: 'Open on a wide screen, a narrow rail on a smaller one.' },
  { id: 'hidden', name: 'Hidden', note: 'Always behind the menu button, on every screen size.' },
];

function readSidebar(): { mode: SidebarMode; layout: SidebarLayout } {
  try {
    const raw = JSON.parse(localStorage.getItem(SIDEBAR_KEY) ?? 'null');
    if (raw && typeof raw === 'object') {
      return {
        mode: raw.mode === 'rail' ? 'rail' : 'open',
        layout: LAYOUTS.some((l) => l.id === raw.layout) ? raw.layout : 'docked',
      };
    }
  } catch {
    // unreadable: the defaults
  }
  return { mode: 'open', layout: 'docked' };
}

function readMenu(): { order: string[]; hidden: string[] } {
  try {
    const raw = JSON.parse(localStorage.getItem(MENU_KEY) ?? 'null');
    if (raw && typeof raw === 'object') {
      const keys = (v: unknown) => (Array.isArray(v) ? v.filter((k): k is string => typeof k === 'string') : []);
      return { order: keys(raw.order), hidden: keys(raw.hidden) };
    }
  } catch {
    // unreadable: the default order
  }
  return { order: [], hidden: [] };
}

const saved = readSidebar();
const menu = readMenu();

export const shell = $state<{
  mode: SidebarMode;
  layout: SidebarLayout;
  drawer: boolean;
  picked: string | null;
  visit: number;
  /** The window is at least AUTO_WIDE wide (auto layout only). */
  wide: boolean;
  /** Edit mode: drag handles, an eye per entry, Reset. */
  editing: boolean;
  /** The menu's own order (keys); entries not in it follow in their default order. */
  order: string[];
  /** Entries hidden from the menu (shown dimmed in edit mode). */
  hidden: string[];
}>({
  mode: saved.mode,
  layout: saved.layout,
  drawer: false,
  picked: null,
  visit: 0,
  wide: true,
  editing: false,
  order: menu.order,
  hidden: menu.hidden,
});

function saveSidebar() {
  try {
    localStorage.setItem(SIDEBAR_KEY, JSON.stringify({ v: 1, mode: shell.mode, layout: shell.layout }));
  } catch {
    // storage is off: the choice lasts until the page closes
  }
}

function saveMenu() {
  try {
    localStorage.setItem(MENU_KEY, JSON.stringify({ v: 1, order: shell.order, hidden: shell.hidden }));
  } catch {
    // storage is off: the order lasts until the page closes
  }
}

export function toggleMode() {
  shell.mode = shell.mode === 'open' ? 'rail' : 'open';
  saveSidebar();
}

export function setLayout(layout: SidebarLayout) {
  shell.layout = layout;
  saveSidebar();
}

/** Is the docked menu a rail right now (edit mode always opens it wide)? */
export function isRail(): boolean {
  if (shell.editing) return false;
  if (shell.layout === 'auto') return !shell.wide;
  return shell.layout === 'docked' && shell.mode === 'rail';
}

/** The entries of one group in the menu's own order (hidden ones too; the caller decides). */
export function ordered(group: MenuEntry['group']): MenuEntry[] {
  const list = MENU.filter((e) => e.group === group);
  const at = (k: string) => {
    const i = shell.order.indexOf(k);
    return i === -1 ? Number.MAX_SAFE_INTEGER : i;
  };
  // a stable sort: entries the saved order does not know keep their default place among themselves
  return list.map((e, i) => ({ e, i })).sort((a, b) => at(a.e.key) - at(b.e.key) || a.i - b.i).map((x) => x.e);
}

/** Move an entry within its group, by `delta` places (or to an index with `to`). Returns its new place, 0-based. */
export function moveEntry(key: string, delta: number): number {
  const entry = MENU.find((e) => e.key === key);
  if (!entry) return -1;
  const list = ordered(entry.group).map((e) => e.key);
  const from = list.indexOf(key);
  const to = Math.max(0, Math.min(list.length - 1, from + delta));
  if (to === from) return from;
  list.splice(from, 1);
  list.splice(to, 0, key);
  // keep the other group's saved order as it was
  const other = shell.order.filter((k) => MENU.find((e) => e.key === k)?.group !== entry.group);
  shell.order = entry.group === 'main' ? [...list, ...other] : [...other, ...list];
  saveMenu();
  return to;
}

export function setHidden(key: string, hide: boolean) {
  const rest = shell.hidden.filter((k) => k !== key);
  shell.hidden = hide ? [...rest, key] : rest;
  saveMenu();
}

/** Back to the screen files' own order, nothing hidden. */
export function resetMenu() {
  shell.order = [];
  shell.hidden = [];
  try {
    localStorage.removeItem(MENU_KEY);
  } catch {
    // storage is off: nothing was saved
  }
}

/** The drawer closes by itself when the window grows past the drawer width; auto follows the width. */
export function watchWidth(): () => void {
  const mq = matchMedia(`(min-width: ${DRAWER_BELOW}px)`);
  const wide = matchMedia(`(min-width: ${AUTO_WIDE}px)`);
  const on = () => {
    if (mq.matches && shell.layout !== 'hidden') shell.drawer = false;
  };
  const onWide = () => (shell.wide = wide.matches);
  onWide();
  mq.addEventListener('change', on);
  wide.addEventListener('change', onWide);
  return () => {
    mq.removeEventListener('change', on);
    wide.removeEventListener('change', onWide);
  };
}
