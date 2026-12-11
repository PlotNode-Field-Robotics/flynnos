import { expect, test } from '@playwright/test';
import { day } from '../src/lib/find';
import type { IndexItem } from '../src/lib/localIndex.svelte';
import {
  addDays,
  byDay,
  cardsPerRow,
  chunk,
  dateColumn,
  dayValue,
  daysInMonth,
  monthGrid,
  monthOf,
  shiftMonth,
  timelineEntries,
  validMonth,
  weekday,
} from '../src/lib/viewsLayouts';

// The pure core of the calendar, gallery and timeline layouts, with no
// browser. (The web app has no unit test runner, so these run as Playwright
// tests that never open a page.) All data is synthetic.

const HOUR = 3_600_000;
const item = (id: string, updated: number | null): IndexItem =>
  ({ id, kind: 'task', title: `Synthetic ${id}`, status: null, tags: [], updated, v: null, lc: { id, title: id, tags: [], kind: 'task', status: '' } }) as IndexItem;
const dateOf = (i: IndexItem) => day(i.updated);

test('days are counted on the text, with leap years and month ends right', () => {
  expect(addDays('2024-02-28', 1)).toBe('2024-02-29');
  expect(addDays('2024-02-28', 2)).toBe('2024-03-01');
  expect(addDays('2025-02-28', 1)).toBe('2025-03-01');
  expect(addDays('2025-12-31', 1)).toBe('2026-01-01');
  expect(addDays('2026-01-01', -1)).toBe('2025-12-31');
  expect(addDays('2000-03-01', -1)).toBe('2000-02-29');
  expect(addDays('1900-03-01', -1)).toBe('1900-02-28');
  expect(addDays('2025-10-09', 400)).toBe('2026-11-13');
  // 0 is Monday
  expect(weekday('1970-01-01')).toBe(3);
  expect(weekday('2025-10-06')).toBe(0);
  expect(weekday('2025-10-12')).toBe(6);
  expect(weekday('1969-12-29')).toBe(0);
  expect(weekday('2024-02-29')).toBe(3);
});

test('months: validation, shifting across years, lengths', () => {
  expect(validMonth('2025-10')).toBe('2025-10');
  for (const bad of ['2025-13', '2025-00', '2025-1', '25-10', '2025-10-01', 'soon', '']) expect(validMonth(bad)).toBeNull();
  expect(monthOf('2025-10-09')).toBe('2025-10');
  expect(shiftMonth('2025-12', 1)).toBe('2026-01');
  expect(shiftMonth('2026-01', -1)).toBe('2025-12');
  expect(shiftMonth('2025-10', -10)).toBe('2024-12');
  expect(shiftMonth('2025-10', 24)).toBe('2027-10');
  expect(daysInMonth('2024-02')).toBe(29);
  expect(daysInMonth('2025-02')).toBe(28);
  expect(daysInMonth('2100-02')).toBe(28);
  expect(daysInMonth('2000-02')).toBe(29);
  expect(daysInMonth('2025-04')).toBe(30);
  expect(daysInMonth('2025-12')).toBe(31);
});

test('the month grid is Monday first, in whole weeks, with blanks around the month', () => {
  const g = monthGrid('2025-10');
  // 1 October 2025 is a Wednesday
  expect(g[0]).toEqual([null, null, '2025-10-01', '2025-10-02', '2025-10-03', '2025-10-04', '2025-10-05']);
  expect(g.every((w) => w.length === 7)).toBe(true);
  expect(g.flat().filter((d) => d !== null)).toHaveLength(31);
  expect(g.at(-1)!.at(-1)).toBeNull();
  // a month that starts on a Monday and has 28 days is four full weeks
  expect(monthGrid('2027-02')).toHaveLength(4);
  expect(monthGrid('2027-02')[0]![0]).toBe('2027-02-01');
  // a Sunday start: six blanks first
  expect(monthGrid('2026-02')[0]!.filter((d) => d === null)).toHaveLength(6);
  // a long month starting late runs to six weeks
  expect(monthGrid('2025-03')).toHaveLength(6);
});

test('the date column is the first listed column of type date, and none when there is none', () => {
  const cols = [
    { name: 'title', type: 'text' },
    { name: 'updated', type: 'date' },
    { name: 'due', type: 'date' },
  ];
  expect(dateColumn(['title', 'updated'], cols)?.name).toBe('updated');
  expect(dateColumn(['title', 'due', 'updated'], cols)?.name).toBe('due');
  expect(dateColumn(['title'], cols)).toBeNull();
  expect(dateColumn(['nope'], cols)).toBeNull();
  expect(dayValue('2025-10-09')).toBe('2025-10-09');
  for (const bad of ['', '9 Oct', '2025-10-9', '2025-10-09T10:00']) expect(dayValue(bad)).toBeNull();
});

test('by day keeps the order of the rows inside a day and leaves the undated out', () => {
  const t0 = Date.UTC(2025, 9, 9, 8, 0, 0);
  const rows = [item('FT-3', t0 + 2 * HOUR), item('FT-1', t0), item('FT-4', null), item('FT-2', t0 + 30 * HOUR)];
  const m = byDay(rows, dateOf);
  expect([...m.keys()]).toEqual(['2025-10-09', '2025-10-10']);
  expect(m.get('2025-10-09')!.map((i) => i.id)).toEqual(['FT-3', 'FT-1']);
});

test('a day is the fixed day of the stamp: late evening stays on its day', () => {
  const late = Date.UTC(2025, 9, 9, 23, 59, 59);
  const early = Date.UTC(2025, 9, 10, 0, 0, 0);
  const m = byDay([item('FT-1', late), item('FT-2', early)], dateOf);
  expect(m.get('2025-10-09')!.map((i) => i.id)).toEqual(['FT-1']);
  expect(m.get('2025-10-10')!.map((i) => i.id)).toEqual(['FT-2']);
});

test('timeline entries: a heading per day, newest first or oldest first, undated last', () => {
  const t0 = Date.UTC(2025, 9, 9, 8, 0, 0);
  const rows = [item('FT-1', t0), item('FT-2', t0 + 30 * HOUR), item('FT-3', null), item('FT-4', t0 + HOUR)];
  const shape = (dir: 'asc' | 'desc') =>
    timelineEntries(rows, dateOf, dir).map((e) => (e.type === 'day' ? `${e.day ?? 'none'}:${e.count}` : e.item.id));
  expect(shape('desc')).toEqual(['2025-10-10:1', 'FT-2', '2025-10-09:2', 'FT-1', 'FT-4', 'none:1', 'FT-3']);
  expect(shape('asc')).toEqual(['2025-10-09:2', 'FT-1', 'FT-4', '2025-10-10:1', 'FT-2', 'none:1', 'FT-3']);
  // keys are unique (the scroller keys its rows by them)
  const keys = timelineEntries(rows, dateOf, 'desc').map((e) => e.key);
  expect(new Set(keys).size).toBe(keys.length);
  expect(timelineEntries([], dateOf, 'desc')).toEqual([]);
});

test('rows that do not arrive sorted by day still group by day', () => {
  const t0 = Date.UTC(2025, 9, 9, 8, 0, 0);
  // sorted by title, so the days alternate
  const rows = [item('A', t0), item('B', t0 + 30 * HOUR), item('C', t0 + HOUR), item('D', t0 + 31 * HOUR)];
  const heads = timelineEntries(rows, dateOf, 'desc').filter((e) => e.type === 'day');
  expect(heads).toHaveLength(2);
});

test('the gallery cuts rows to the width and never to fewer than one', () => {
  expect(cardsPerRow(0, 200, 12)).toBe(1);
  expect(cardsPerRow(100, 200, 12)).toBe(1);
  expect(cardsPerRow(200, 200, 12)).toBe(1);
  expect(cardsPerRow(412, 200, 12)).toBe(2);
  expect(cardsPerRow(411, 200, 12)).toBe(1);
  expect(cardsPerRow(900, 200, 12)).toBe(4);
  expect(chunk([1, 2, 3, 4, 5], 2)).toEqual([[1, 2], [3, 4], [5]]);
  expect(chunk([], 3)).toEqual([]);
});
