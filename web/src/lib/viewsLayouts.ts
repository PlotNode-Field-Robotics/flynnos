// The pure parts of the calendar, gallery and timeline layouts of the Views
// screen. No DOM, no `Date`: every day is a `YYYY-MM-DD` string in the zone
// `day()` (find.ts) reads in, and the calendar maths is whole-day counting on
// those strings, so no time zone or daylight-saving hour can move an item to
// the next day.

import type { IndexItem } from './localIndex.svelte';

const DAY = /^\d{4}-\d{2}-\d{2}$/;
const MONTH = /^(\d{4})-(0[1-9]|1[0-2])$/;

/** A day column's text as a day, or null (no value there). */
export function dayValue(text: string): string | null {
  return DAY.test(text) ? text : null;
}

/**
 * The column a date layout places items by: the first the view lists whose
 * type is `date`. A later column (a due date) works by being listed here and
 * given a value in `cellText`; nothing in the layouts names it.
 */
export function dateColumn<C extends { name: string; type: string }>(listed: readonly string[], columns: readonly C[]): C | null {
  for (const name of listed) {
    const c = columns.find((x) => x.name === name);
    if (c && c.type === 'date') return c;
  }
  return null;
}

// ---- days as counted numbers (days since 1970-01-01, proleptic Gregorian) ----

function toNumber(d: string): number {
  const y0 = Number(d.slice(0, 4));
  const m = Number(d.slice(5, 7));
  const dd = Number(d.slice(8, 10));
  const y = m <= 2 ? y0 - 1 : y0;
  const era = Math.floor(y / 400);
  const yoe = y - era * 400;
  const doy = Math.floor((153 * (m + (m > 2 ? -3 : 9)) + 2) / 5) + dd - 1;
  const doe = yoe * 365 + Math.floor(yoe / 4) - Math.floor(yoe / 100) + doy;
  return era * 146097 + doe - 719468;
}

const pad = (n: number, w: number) => String(n).padStart(w, '0');

function fromNumber(z0: number): string {
  const z = z0 + 719468;
  const era = Math.floor(z / 146097);
  const doe = z - era * 146097;
  const yoe = Math.floor((doe - Math.floor(doe / 1460) + Math.floor(doe / 36524) - Math.floor(doe / 146096)) / 365);
  const doy = doe - (365 * yoe + Math.floor(yoe / 4) - Math.floor(yoe / 100));
  const mp = Math.floor((5 * doy + 2) / 153);
  const d = doy - Math.floor((153 * mp + 2) / 5) + 1;
  const m = mp < 10 ? mp + 3 : mp - 9;
  const y = yoe + era * 400 + (m <= 2 ? 1 : 0);
  return `${pad(y, 4)}-${pad(m, 2)}-${pad(d, 2)}`;
}

/** The day `n` days after `d` (before, when `n` is negative). */
export function addDays(d: string, n: number): string {
  return fromNumber(toNumber(d) + n);
}

/** 0 for Monday to 6 for Sunday. */
export function weekday(d: string): number {
  // 1970-01-01 was a Thursday (3 when Monday is 0)
  return (((toNumber(d) + 3) % 7) + 7) % 7;
}

// ---- months, as `YYYY-MM` ----

/** The month text when it is one (`2026-02`), else null. */
export function validMonth(s: string): string | null {
  return MONTH.test(s) ? s : null;
}

export const monthOf = (d: string): string => d.slice(0, 7);

export function shiftMonth(month: string, by: number): string {
  const y = Number(month.slice(0, 4));
  const n = y * 12 + (Number(month.slice(5, 7)) - 1) + by;
  return `${pad(Math.floor(n / 12), 4)}-${pad((n % 12) + 1, 2)}`;
}

export function daysInMonth(month: string): number {
  return toNumber(`${shiftMonth(month, 1)}-01`) - toNumber(`${month}-01`);
}

/** The weeks of a month, Monday first: a day text, or null for a blank before the 1st or after the last. */
export function monthGrid(month: string): (string | null)[][] {
  const blanks = weekday(`${month}-01`);
  const cells: (string | null)[] = Array.from({ length: blanks }, () => null);
  for (let d = 1; d <= daysInMonth(month); d++) cells.push(`${month}-${pad(d, 2)}`);
  while (cells.length % 7 !== 0) cells.push(null);
  const weeks: (string | null)[][] = [];
  for (let i = 0; i < cells.length; i += 7) weeks.push(cells.slice(i, i + 7));
  return weeks;
}

// ---- grouping ----

/** Items by day, in the order given within a day. Items with no day are left out of the map. */
export function byDay(rows: readonly IndexItem[], dateOf: (i: IndexItem) => string | null): Map<string, IndexItem[]> {
  const m = new Map<string, IndexItem[]>();
  for (const r of rows) {
    const d = dateOf(r);
    if (d === null) continue;
    const list = m.get(d);
    if (list) list.push(r);
    else m.set(d, [r]);
  }
  return m;
}

export type TimelineEntry =
  | { type: 'day'; key: string; day: string | null; count: number }
  | { type: 'item'; key: string; item: IndexItem };

/**
 * One flat list for a windowed scroller: a heading for each day, then that
 * day's items. Days run newest first (`desc`) or oldest first; items with no
 * day come last under their own heading. Within a day the order of `rows` (the
 * view's sort) is kept, so the rows need not arrive sorted by day.
 */
export function timelineEntries(rows: readonly IndexItem[], dateOf: (i: IndexItem) => string | null, dir: 'asc' | 'desc'): TimelineEntry[] {
  const days = byDay(rows, dateOf);
  const order = [...days.keys()].sort();
  if (dir === 'desc') order.reverse();
  const out: TimelineEntry[] = [];
  for (const d of order) {
    const list = days.get(d) ?? [];
    out.push({ type: 'day', key: `day:${d}`, day: d, count: list.length });
    for (const item of list) out.push({ type: 'item', key: `item:${item.id}`, item });
  }
  const undated = rows.filter((r) => dateOf(r) === null);
  if (undated.length > 0) {
    out.push({ type: 'day', key: 'day:none', day: null, count: undated.length });
    for (const item of undated) out.push({ type: 'item', key: `item:${item.id}`, item });
  }
  return out;
}

/** Cards per row for a gallery this wide (px); never fewer than one. */
export function cardsPerRow(width: number, card: number, gap: number): number {
  return Math.max(1, Math.floor((width + gap) / (card + gap)));
}

/** `rows` cut into runs of `n`, the rows of a gallery. */
export function chunk<T>(rows: readonly T[], n: number): T[][] {
  const out: T[][] = [];
  for (let i = 0; i < rows.length; i += n) out.push(rows.slice(i, i + n));
  return out;
}
