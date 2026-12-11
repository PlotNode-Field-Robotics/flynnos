// The registry: what kinds of item exist and how the Views screen shows them
// (Portal stage 5). It is data from GET /api/v1/registry; nothing here names a
// kind, a field or a view. A new kind or view is a data change on the server.
//
// A row of a view is a row of the item index kept on this device (id, kind,
// title, status, tags, updated), so a view can only name those columns. The
// server checks that; the page also skips anything it cannot draw (an unknown
// layout, a column it was not told about) instead of failing.

import { getJson } from './api';
import { day } from './find';
import type { IndexItem } from './localIndex.svelte';

/** The layouts this build can draw. The server may list more later; they are skipped. */
export const DRAWN_LAYOUTS = ['list', 'table', 'calendar', 'gallery', 'timeline'] as const;
export type Layout = (typeof DRAWN_LAYOUTS)[number];

export interface ColumnDef {
  name: string;
  label: string;
  /** text | select | tags | date */
  type: string;
  sort: boolean;
  filter: boolean;
}

export interface SortSpec {
  column: string;
  dir: 'asc' | 'desc';
}

export interface ViewDef {
  id: string;
  label: string;
  layout: Layout;
  columns: string[];
  sort: SortSpec | null;
  filters: string[];
}

export interface FieldDef {
  name: string;
  type: string;
  required: boolean;
  options?: string[];
}

export interface KindDef {
  name: string;
  prefix: string;
  label: string;
  singular: string;
  /** A design token name: live | needs | up | down | plain. */
  accent: string;
  default_view: string;
  views: ViewDef[];
  fields: FieldDef[];
}

export interface Registry {
  version: string;
  item_path: string;
  columns: ColumnDef[];
  kinds: KindDef[];
}

const str = (v: unknown): string => (typeof v === 'string' ? v : '');
const strs = (v: unknown): string[] => (Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string') : []);
const isLayout = (v: string): v is Layout => (DRAWN_LAYOUTS as readonly string[]).includes(v);

function parseView(v: unknown, known: Set<string>): ViewDef | null {
  if (!v || typeof v !== 'object') return null;
  const o = v as Record<string, unknown>;
  const layout = str(o.layout);
  const id = str(o.id);
  if (!id || !isLayout(layout)) return null;
  const columns = strs(o.columns).filter((c) => known.has(c));
  if (columns.length === 0) return null;
  const s = o.sort as Record<string, unknown> | null | undefined;
  const sort: SortSpec | null =
    s && known.has(str(s.column)) && (s.dir === 'asc' || s.dir === 'desc') ? { column: str(s.column), dir: s.dir } : null;
  return { id, label: str(o.label) || id, layout, columns, sort, filters: strs(o.filters).filter((c) => known.has(c)) };
}

/** Shape-check the server's answer. Null when it is not a registry at all. */
export function parseRegistry(raw: unknown): Registry | null {
  if (!raw || typeof raw !== 'object') return null;
  const o = raw as Record<string, unknown>;
  if (!Array.isArray(o.columns) || !Array.isArray(o.kinds)) return null;
  const columns: ColumnDef[] = [];
  for (const c of o.columns as Record<string, unknown>[]) {
    if (!c || typeof c.name !== 'string') continue;
    columns.push({
      name: c.name,
      label: str(c.label) || c.name,
      type: str(c.type) || 'text',
      sort: c.sort === true,
      filter: c.filter === true,
    });
  }
  const known = new Set(columns.map((c) => c.name));
  const kinds: KindDef[] = [];
  for (const k of o.kinds as Record<string, unknown>[]) {
    if (!k || typeof k.name !== 'string') continue;
    const views = (Array.isArray(k.views) ? k.views : []).map((v) => parseView(v, known)).filter((v): v is ViewDef => v !== null);
    if (views.length === 0) continue;
    kinds.push({
      name: k.name,
      prefix: str(k.prefix),
      label: str(k.label) || k.name,
      singular: str(k.singular) || k.name,
      accent: str(k.accent) || 'plain',
      default_view: str(k.default_view),
      views,
      fields: Array.isArray(k.fields)
        ? (k.fields as Record<string, unknown>[])
            .filter((f) => f && typeof f.name === 'string')
            .map((f) => ({
              name: str(f.name),
              type: str(f.type),
              required: f.required === true,
              ...(Array.isArray(f.options) ? { options: strs(f.options) } : {}),
            }))
        : [],
    });
  }
  return { version: str(o.version), item_path: str(o.item_path) || '/i/{id}', columns, kinds };
}

const SAVED = 'flynn-registry';

/**
 * Keep the last good registry document on this device. It describes kinds and
 * views only (no item data), so it needs no sign-out wipe; it is replaced by
 * every good answer and keyed by the server's version.
 */
export function saveRegistry(raw: unknown, reg: Registry): void {
  try {
    localStorage.setItem(SAVED, JSON.stringify({ version: reg.version, raw }));
  } catch {
    // storage full or off: the screen still works, it just cannot use a copy offline
  }
}

/** The saved copy, or null (none, or one this page cannot read). */
export function savedRegistry(): Registry | null {
  try {
    const t = localStorage.getItem(SAVED);
    if (!t) return null;
    const o = JSON.parse(t) as { raw?: unknown };
    return parseRegistry(o.raw);
  } catch {
    return null;
  }
}

/**
 * Plain views for kinds the page has no registry for: a list and a table over
 * the index's own columns. Used only when the server sent none and none is
 * saved, so rows can still be drawn.
 */
export function basicRegistry(kinds: string[]): Registry {
  const columns: ColumnDef[] = [
    { name: 'id', label: 'ID', type: 'text', sort: true, filter: false },
    { name: 'title', label: 'Title', type: 'text', sort: true, filter: false },
    { name: 'kind', label: 'Kind', type: 'text', sort: true, filter: false },
    { name: 'status', label: 'Status', type: 'select', sort: true, filter: true },
    { name: 'tags', label: 'Tags', type: 'tags', sort: false, filter: true },
    { name: 'updated', label: 'Updated', type: 'date', sort: true, filter: false },
  ];
  const sort: SortSpec = { column: 'updated', dir: 'desc' };
  const views: ViewDef[] = [
    { id: 'table', label: 'Table', layout: 'table', columns: ['id', 'title', 'status', 'tags', 'updated'], sort, filters: ['status', 'tags'] },
    { id: 'list', label: 'List', layout: 'list', columns: ['title', 'status', 'updated'], sort, filters: ['status', 'tags'] },
  ];
  return {
    version: 'basic',
    item_path: '/i/{id}',
    columns,
    kinds: [...kinds].sort().map((name) => ({
      name,
      prefix: '',
      label: name.charAt(0).toUpperCase() + name.slice(1).replace(/_/g, ' '),
      singular: name.replace(/_/g, ' '),
      accent: 'plain',
      default_view: 'table',
      views,
      fields: [],
    })),
  };
}

export async function fetchRegistry(signal?: AbortSignal): Promise<Registry> {
  const raw = await getJson<unknown>('/registry', signal);
  const reg = parseRegistry(raw);
  if (!reg) throw new Error('registry is not in a shape this page knows');
  saveRegistry(raw, reg);
  return reg;
}

/** The address of an item's page (another screen draws it). */
export function itemHref(reg: Registry, id: string): string {
  return reg.item_path.replace('{id}', encodeURIComponent(id));
}

/** The view a kind opens with. */
export function defaultView(kind: KindDef): ViewDef {
  return kind.views.find((v) => v.id === kind.default_view) ?? kind.views[0]!;
}

/** What a column shows for an item, as plain text. */
export function cellText(item: IndexItem, column: string): string {
  switch (column) {
    case 'id':
      return item.id;
    case 'title':
      return item.title || '(untitled)';
    case 'kind':
      return item.kind;
    case 'status':
      return item.status ?? '';
    case 'tags':
      return item.tags.join(', ');
    case 'updated':
      return day(item.updated) ?? '';
    default:
      return '';
  }
}

/** The values of a filterable column on one item (a list: tags hold many). */
export function valuesOf(item: IndexItem, column: string): string[] {
  if (column === 'tags') return item.tags;
  if (column === 'status') return item.status ? [item.status] : [];
  if (column === 'kind') return [item.kind];
  return [];
}

/** `FT-9` before `FT-10`: the prefix, then the number. */
export function idCompare(a: string, b: string): number {
  const m = /^([A-Za-z]+)-(\d+)$/;
  const x = m.exec(a);
  const y = m.exec(b);
  if (x && y) return x[1]!.localeCompare(y[1]!) || Number(x[2]) - Number(y[2]);
  return a.localeCompare(b);
}

function compare(a: IndexItem, b: IndexItem, column: string): number {
  switch (column) {
    case 'id':
      return idCompare(a.id, b.id);
    case 'updated': {
      // no date sorts last in either direction: handled by the caller
      return (a.updated ?? 0) - (b.updated ?? 0);
    }
    default:
      return cellText(a, column).toLowerCase().localeCompare(cellText(b, column).toLowerCase());
  }
}

export interface Shape {
  /** The kind wanted; empty means every kind (a smart filter's rows). */
  kind: string;
  q: string;
  /** column name to the one value wanted ('' means all) */
  filters: Record<string, string>;
  sort: SortSpec | null;
}

/** Rows of one kind, narrowed by the text and the filters, in order. */
export function shape(items: IndexItem[], s: Shape): IndexItem[] {
  const words = s.q.toLowerCase().split(/\s+/).filter(Boolean);
  const wanted = Object.entries(s.filters).filter(([, v]) => v !== '');
  const out = items.filter((i) => {
    if (s.kind !== '' && i.kind !== s.kind) return false;
    for (const w of words) {
      if (!(i.lc.id.includes(w) || i.lc.title.includes(w) || i.lc.status.includes(w) || i.lc.tags.some((t) => t.includes(w)))) {
        return false;
      }
    }
    return wanted.every(([col, v]) => valuesOf(i, col).includes(v));
  });
  const sort = s.sort;
  const sign = sort?.dir === 'desc' ? -1 : 1;
  out.sort((a, b) => {
    if (sort) {
      // an item with no date goes last whichever way the sort runs
      if (sort.column === 'updated' && (a.updated === null) !== (b.updated === null)) return a.updated === null ? 1 : -1;
      const c = compare(a, b, sort.column);
      if (c !== 0) return c * sign;
    }
    return idCompare(a.id, b.id);
  });
  return out;
}

/** The distinct values of a filter column among these items, in order. */
export function choices(items: IndexItem[], kind: string, column: string): string[] {
  const seen = new Set<string>();
  for (const i of items) if (i.kind === kind) for (const v of valuesOf(i, column)) seen.add(v);
  return [...seen].sort((a, b) => a.localeCompare(b));
}
