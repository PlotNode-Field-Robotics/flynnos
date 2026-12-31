// The Tickets screen's layouts (FT-668): List (the grouped list), Table,
// Timeline and Board, all drawn inside the one Tickets screen over the same
// filtered rows. Pure helpers here (no DOM, no network): which layout is
// kept, how the table sorts, how the board's columns map to statuses, and how
// the timeline places tickets on weeks.

import type { IndexItem } from './localIndex.svelte';
import { idCompare } from './registry';
import { PRIORITIES, STATUS_GROUP_WORDS, areaOf, dueOf, makerOf, statusGroup, statusesOf, type StatusGroup } from './tickets';

export const LAYOUTS = [
  { id: 'list', label: 'List' },
  { id: 'table', label: 'Table' },
  { id: 'timeline', label: 'Timeline' },
  { id: 'board', label: 'Board' },
] as const;

export type LayoutId = (typeof LAYOUTS)[number]['id'];

export function isLayout(v: string): v is LayoutId {
  return LAYOUTS.some((l) => l.id === v);
}

/** Where the last layout picked is kept on this device. */
export const LAYOUT_KEY = 'flynnos-tickets-layout';

export function loadLayout(): LayoutId {
  try {
    const v = localStorage.getItem(LAYOUT_KEY) ?? '';
    return isLayout(v) ? v : 'list';
  } catch {
    return 'list';
  }
}

export function saveLayout(l: LayoutId) {
  try {
    if (l === 'list') localStorage.removeItem(LAYOUT_KEY);
    else localStorage.setItem(LAYOUT_KEY, l);
  } catch {
    // no storage (private mode): the choice lasts for this page only
  }
}

/** The smart filters that are questions about tickets: the only ones the Tickets screen offers. */
export const TICKET_SMART = new Set(['blocked-on-me', 'due-this-week']);

// ---- the table ----

export const TABLE_COLUMNS = [
  { id: 'id', label: 'ID' },
  { id: 'kind', label: 'Kind' },
  { id: 'title', label: 'Title' },
  { id: 'by', label: 'Made by' },
  { id: 'status', label: 'Status' },
  { id: 'priority', label: 'Priority' },
  { id: 'area', label: 'Area' },
  { id: 'epic', label: 'Epic' },
  { id: 'due', label: 'Due' },
  { id: 'updated', label: 'Updated' },
] as const;

export type TableColumn = (typeof TABLE_COLUMNS)[number]['id'];

export function isTableColumn(v: string): v is TableColumn {
  return TABLE_COLUMNS.some((c) => c.id === v);
}

export interface TableSort {
  column: TableColumn;
  dir: 'asc' | 'desc';
}

const GROUP_ORDER: StatusGroup[] = STATUS_GROUP_WORDS.map(([g]) => g);

/** A rank for each priority, most pressing first; no priority sorts as `none`. */
const prRank = (p: string | null) => {
  const n = PRIORITIES.indexOf(p ?? 'none');
  return n < 0 ? PRIORITIES.length : n;
};

/** Empty values sort last whichever way the column runs. */
function textCmp(a: string, b: string): number {
  if (a === '' || b === '') return a === b ? 0 : a === '' ? 1 : -1;
  return a.localeCompare(b);
}

/**
 * Sort tickets for the table. Status sorts by its group (Backlog to Canceled),
 * then by its word; priority most pressing first; the epic by its title. A tie
 * falls back to the id, so the order never jumps.
 */
export function sortTickets(rows: readonly IndexItem[], s: TableSort, epicTitle: (id: string) => string): IndexItem[] {
  const sign = s.dir === 'asc' ? 1 : -1;
  const by = (a: IndexItem, b: IndexItem): number => {
    switch (s.column) {
      case 'id':
        return sign * idCompare(a.id, b.id);
      case 'kind':
        return sign * a.kind.localeCompare(b.kind);
      case 'title':
        return sign * textCmp(a.title, b.title);
      case 'by':
        return textCmp(makerOf(a), makerOf(b)) * (makerOf(a) && makerOf(b) ? sign : 1);
      case 'status': {
        const ga = statusGroup(a.kind, a.status);
        const gb = statusGroup(b.kind, b.status);
        const ra = ga ? GROUP_ORDER.indexOf(ga) : GROUP_ORDER.length;
        const rb = gb ? GROUP_ORDER.indexOf(gb) : GROUP_ORDER.length;
        return sign * (ra - rb || (a.status ?? '').localeCompare(b.status ?? ''));
      }
      case 'priority':
        return sign * (prRank(a.priority) - prRank(b.priority));
      case 'area':
        return textCmp(areaOf(a), areaOf(b)) * (areaOf(a) && areaOf(b) ? sign : 1);
      case 'epic': {
        const ea = a.parent ? epicTitle(a.parent) : '';
        const eb = b.parent ? epicTitle(b.parent) : '';
        return textCmp(ea, eb) * (ea && eb ? sign : 1);
      }
      case 'due': {
        const da = dueOf(a) ?? '';
        const db = dueOf(b) ?? '';
        return textCmp(da, db) * (da && db ? sign : 1);
      }
      case 'updated':
        return sign * ((a.updated ?? 0) - (b.updated ?? 0));
    }
  };
  return [...rows].sort((a, b) => by(a, b) || idCompare(a.id, b.id));
}

/** The direction a column starts in when its heading is first clicked: dates and priority most recent or pressing first. */
export function firstDir(c: TableColumn): 'asc' | 'desc' {
  return c === 'updated' ? 'desc' : 'asc';
}

// ---- the board ----

/** The board's columns: the open groups always, Done (and Canceled) only when the Status filter lets them in. */
export function boardColumns(statusFilter: string): StatusGroup[] {
  const cols: StatusGroup[] = ['backlog', 'todo', 'active', 'waiting'];
  if (statusFilter === 'all' || statusFilter === 'done') cols.push('done');
  if (statusFilter === 'canceled') cols.push('canceled');
  // one group picked: only its column
  if (GROUP_ORDER.includes(statusFilter as StatusGroup)) return cols.filter((c) => c === statusFilter);
  return cols;
}

/**
 * The status a ticket of this kind takes when it is moved to a group: the
 * kind's first status in that group (a bug to Active is `fixing`, a build to
 * Active is `doing`). Null when the kind has no status in that group (a chore
 * has no backlog): such a move is refused, not guessed.
 */
export function statusFor(kind: string, group: StatusGroup): string | null {
  return statusesOf(kind).find((s) => statusGroup(kind, s) === group) ?? null;
}

// ---- the timeline ----

/** The day a ticket is placed on: its due day, else a planned or start day when the row carries one. */
export function ticketDate(i: IndexItem): string | null {
  for (const v of [dueOf(i), i.planned, i.start]) {
    if (typeof v === 'string' && /^\d{4}-\d{2}-\d{2}/.test(v)) return v.slice(0, 10);
  }
  return null;
}

/** The Monday (UTC) of the week a day (`2026-12-11`) falls in, as a day. */
export function weekOf(d: string): string {
  const t = Date.UTC(Number(d.slice(0, 4)), Number(d.slice(5, 7)) - 1, Number(d.slice(8, 10)));
  const dow = (new Date(t).getUTCDay() + 6) % 7;
  return new Date(t - dow * 86_400_000).toISOString().slice(0, 10);
}

export interface Week {
  /** The Monday, `2026-12-07`. */
  start: string;
  rows: { day: string; item: IndexItem }[];
}

/**
 * Tickets on weeks, oldest first; the week holding `today` is always there
 * (it carries the today marker) even with nothing in it. Within a week by day,
 * then by id. Tickets with no day are returned apart.
 */
export function timelineWeeks(rows: readonly IndexItem[], today: string, date: (i: IndexItem) => string | null): { weeks: Week[]; undated: IndexItem[] } {
  // a plain Map: built here and returned as an array
  const m = new Map<string, Week>();
  const undated: IndexItem[] = [];
  for (const item of rows) {
    const day = date(item);
    if (!day) {
      undated.push(item);
      continue;
    }
    const start = weekOf(day);
    const w = m.get(start) ?? { start, rows: [] };
    w.rows.push({ day, item });
    m.set(start, w);
  }
  if (m.size > 0) {
    const now = weekOf(today);
    if (!m.has(now)) m.set(now, { start: now, rows: [] });
  }
  const weeks = [...m.values()].sort((a, b) => a.start.localeCompare(b.start));
  for (const w of weeks) w.rows.sort((a, b) => a.day.localeCompare(b.day) || idCompare(a.item.id, b.item.id));
  return { weeks, undated };
}
