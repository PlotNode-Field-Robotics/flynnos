// The Home widgets: which tiles Home shows. All are off until chosen, and the
// choice is kept on this device only (localStorage, one key, never sent to the
// server), like Appearance. The tile *values* never come from here: they come
// from ARCADE (health strip, /tiles). A widget whose source is not set up is
// listed as "Not set up" and shows nothing on Home but that (RL-16).

export const STORAGE_KEY = 'flynnos.widgets';

export type WidgetSource = 'arcade' | 'portal' | 'ha-link' | 'ha-tile';

export interface WidgetDef {
  /** Stable key kept in storage. */
  id: string;
  name: string;
  source: WidgetSource;
  /** For `ha-tile`: the `[[ha_read.tile]]` id that feeds it. */
  tile?: string;
}

/** The named set (F-063.4), in the order they show. */
export const WIDGETS: readonly WidgetDef[] = [
  { id: 'power', name: 'Power', source: 'ha-tile', tile: 'power' },
  { id: 'arcade', name: 'ARCADE', source: 'arcade' },
  { id: 'ha', name: 'HA', source: 'ha-link' },
  { id: 'pi5', name: 'Pi 5', source: 'ha-tile', tile: 'pi5' },
  { id: 'saw', name: 'S.A.W.', source: 'ha-tile', tile: 'saw' },
  { id: 'media', name: 'Media server', source: 'ha-tile', tile: 'media' },
  { id: 'portal', name: 'Portal health', source: 'portal' },
];

const KNOWN_TILE = new Set(WIDGETS.map((w) => w.tile).filter(Boolean));

/** Any other configured Home Assistant tile can be turned on too. */
export function extraWidgets(tileIds: { id: string; label: string }[]): WidgetDef[] {
  return tileIds
    .filter((t) => !KNOWN_TILE.has(t.id))
    .map((t) => ({ id: `ha:${t.id}`, name: t.label, source: 'ha-tile' as const, tile: t.id }));
}

function read(): string[] {
  try {
    const raw = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? 'null');
    if (raw && Array.isArray(raw.on)) return raw.on.filter((x: unknown): x is string => typeof x === 'string');
  } catch {
    // unreadable: nothing is on
  }
  return [];
}

export const widgets = $state<{ on: string[] }>({ on: read() });

export const isOn = (id: string): boolean => widgets.on.includes(id);

export function setWidget(id: string, on: boolean) {
  const rest = widgets.on.filter((x) => x !== id);
  widgets.on = on ? [...rest, id] : rest;
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify({ v: 1, on: widgets.on }));
  } catch {
    // storage is off (private mode): the choice lasts until the page closes
  }
}

/** Another tab changed it: follow. Returns the stop. */
export function followWidgets(): () => void {
  const h = (e: StorageEvent) => {
    if (e.key === STORAGE_KEY) widgets.on = read();
  };
  window.addEventListener('storage', h);
  return () => window.removeEventListener('storage', h);
}
