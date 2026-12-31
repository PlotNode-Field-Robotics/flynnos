// The side menu (FT-541): its entries come from the screen files
// (web/src/screens/<id>.json, the `menu` field), so a new screen adds itself
// to the menu without a shared list being edited. Main holds the first five
// places; More holds the rest, under them.

import { DEFS, route, type MenuDef, type ScreenDef } from './router.svelte';

export interface MenuEntry {
  key: string;
  label: string;
  icon: string;
  group: 'main' | 'more' | 'foot';
  order: number;
  /** The screen it opens. */
  screen: string;
  /** The address it opens: the screen's path, plus its starting query if any. */
  href: string;
  /** The starting query as pairs (empty when there is none). */
  query: [string, string][];
  /** Its own GEM page, when it has one. */
  help?: string;
}

function entriesOf(d: ScreenDef): MenuEntry[] {
  if (!d.menu) return [];
  const list: MenuDef[] = Array.isArray(d.menu) ? d.menu : [d.menu];
  return list.map((m) => ({
    key: m.key,
    label: m.label ?? d.label ?? d.id,
    icon: m.icon,
    group: m.group,
    order: m.order,
    screen: d.id,
    href: d.path + (m.query ? `?${m.query}` : ''),
    query: m.query ? [...new URLSearchParams(m.query).entries()] : [],
    help: m.help,
  }));
}

/** Every menu entry, each group in its default order. */
const RANK = { main: 0, more: 1, foot: 2 } as const;
export const MENU: MenuEntry[] = DEFS.flatMap(entriesOf).sort(
  (a, b) => RANK[a.group] - RANK[b.group] || a.order - b.order || a.key.localeCompare(b.key),
);

/**
 * The entry lit for a screen. Several entries can open one screen (Tickets and
 * Codex both open Views): the one whose starting query the address still
 * carries wins, then the one last picked, then the one with no query. A screen
 * with no entry lights the entry of the screen named in its `under`.
 */
export function currentKey(view: string | null, search: string, picked: string | null): string | null {
  const here = MENU.filter((e) => e.screen === view);
  if (here.length === 0) {
    const under = DEFS.find((d) => d.id === view)?.under;
    return under ? (MENU.find((e) => e.screen === under && e.query.length === 0)?.key ?? null) : null;
  }
  const params = new URLSearchParams(search);
  const matching = here.filter((e) => e.query.length > 0 && e.query.every(([k, v]) => params.get(k) === v));
  if (matching.length > 0) return (matching.find((e) => e.key === picked) ?? matching[0]!).key;
  if (picked && here.some((e) => e.key === picked)) return picked;
  return (here.find((e) => e.query.length === 0) ?? here[0]!).key;
}

/** The entry lit right now: from the address and the entry picked for this history step, so Back and Forward follow. */
export function litKey(): string | null {
  // an open ticket is still Tickets (FT-1677), as is Categories; an article is Codex; other records light nothing
  if (route.view === 'categories' || (route.view === 'item' && /^FT-\d+$/.test(route.id ?? ''))) return 'tickets';
  if (route.view === 'item' && /^CDX-\d+$/.test(route.id ?? '')) return 'codex';
  return currentKey(route.view, route.view === null ? '' : route.search, route.menu);
}
