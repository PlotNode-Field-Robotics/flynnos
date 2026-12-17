// The GEM list, which folds by section (FT-706): what goes in which section,
// the words on a row, and which sections are open on this device.

import type { Block, Span } from './markdown';
import { blocks } from './markdown';
import type { GemHit, GemRow } from './gem';
import { filterRows } from './gem';
import { MENU } from './menu';
import { screenOf } from './router.svelte';
import { statusGroup } from './tickets';

export interface GemGroup {
  key: string;
  /** Empty for the rows straight under the section. */
  label: string;
  rows: GemRow[];
}

export interface GemSection {
  key: string;
  label: string;
  count: number;
  groups: GemGroup[];
}

const SECTIONS: { key: string; label: string; kinds: string[] }[] = [
  { key: 'screens', label: 'Portal screens', kinds: ['web-screen'] },
  { key: 'records', label: 'Records', kinds: ['item-kind', 'guide', 'status', 'link-type'] },
  { key: 'terminal', label: 'Terminal', kinds: ['command', 'settings', 'cli', 'config-key'] },
  { key: 'agents', label: 'For agents', kinds: ['mcp-tool', 'plan-op', 'registry', 'mcp-prompt', 'mcp-resource'] },
];

/** The section a page belongs to. A kind this build does not know is for agents. */
export function sectionOf(row: { kind: string; slug: string }): string {
  if (row.kind === 'guide' && row.slug.startsWith('agent')) return 'agents';
  return SECTIONS.find((s) => s.kinds.includes(row.kind))?.key ?? 'agents';
}

/** The words for it, as the list shows them. */
export const sectionLabel = (row: { kind: string; slug: string }) => SECTIONS.find((s) => s.key === sectionOf(row))!.label;

/** The smaller group a page is in, or '' when it sits straight under its section. */
export function groupOf(row: GemRow): string {
  // pages of one option or one setting go away as the bigger pages are written
  const first = row.id.split(/[ .]/)[0] ?? '';
  switch (row.kind) {
    case 'command':
      return 'Commands';
    case 'settings':
      return 'Settings';
    case 'cli':
      return `Commands, one by one: ${first}`;
    case 'config-key':
      return `Settings, one by one: ${row.id.split('.').slice(0, 2).join('.').replace('[]', '')}`;
    case 'status':
      return 'Statuses, one by one';
    case 'mcp-tool':
      return 'Tools';
    case 'plan-op':
      return 'Changes an agent can make';
    case 'registry':
      return 'Lookup lists';
    case 'mcp-prompt':
    case 'mcp-resource':
      return 'Prompt and resources';
    default:
      return '';
  }
}

/** The words a person would use for a page; its exact name is shown under them. */
export function titleOf(row: { kind: string; id: string }): string {
  if (row.kind === 'web-screen') {
    // the menu's word first: the screen `views` is Tickets to everyone
    const label = MENU.find((e) => e.screen === row.id)?.label ?? screenOf(row.id)?.label ?? screenOf(row.id)?.title;
    if (label) return label;
  }
  if (!['web-screen', 'item-kind', 'guide'].includes(row.kind)) return row.id;
  const words = row.id.replace(/[-_]/g, ' ');
  return words.charAt(0).toUpperCase() + words.slice(1);
}

/** The summary without the title some of them start with, or '' when it only says the name again. */
export function hintOf(row: GemRow): string {
  if (/^(item kind|link type|status) `/.test(row.summary)) return '';
  const t = `${titleOf(row)}: `.toLowerCase();
  const s = row.summary.toLowerCase().startsWith(t) ? row.summary.slice(t.length) : row.summary;
  return (s.charAt(0).toUpperCase() + s.slice(1)).replace(/`/g, '');
}

/** A row as it was found: how good the match is (0 is best) and the line that matched. */
export interface Found {
  row: GemRow;
  rank: number;
  line?: string;
}

/**
 * What the words in the box find. The title a person sees is known only here,
 * so a match in it comes first; the rest is the server's answer, or the names
 * alone while there is none.
 */
export function findRows(rows: GemRow[], text: string, hits: GemHit[] | null): Found[] {
  const want = text.trim().toLowerCase();
  const list = hits ?? filterRows(rows, text).map((r): GemHit => ({ kind: r.kind, slug: r.slug, rank: 1 }));
  const by: Record<string, GemHit | undefined> = Object.fromEntries(list.map((h) => [`${h.kind}/${h.slug}`, h]));
  return rows.flatMap((row) => {
    const title = titleOf(row).toLowerCase();
    const hit = by[`${row.kind}/${row.slug}`];
    if (title === want) return [{ row, rank: 0 }];
    if (title.startsWith(want) || title.includes(` ${want}`)) return [{ row, rank: 1 }];
    return hit ? [{ row, rank: hit.rank + 2, line: hit.line }] : [];
  });
}

/** Letters and digits only, to compare a line with the text on the page. */
const bare = (s: string) => s.toLowerCase().replace(/[^\p{L}\p{N}]/gu, '');

/** The first of the page's blocks that holds `line`; inside a list in a list, the inner one. */
export function blockWith(root: ParentNode, line: string): HTMLElement | undefined {
  const want = bare(line);
  if (want === '') return undefined;
  const all = [...root.querySelectorAll<HTMLElement>('h2, h3, h4, p, li, tr, pre, blockquote')].filter((e) => bare(e.textContent ?? '').includes(want));
  // a whole block that says just this, before a longer one that happens to hold it
  return all.find((e) => bare(e.textContent ?? '') === want) ?? all.find((e) => !all.some((o) => o !== e && e.contains(o)));
}

/** `line` in pieces, with the words that were asked for marked. */
export function pieces(line: string, text: string): { text: string; on: boolean }[] {
  const words = text.trim().split(/\s+/).filter(Boolean).map((w) => w.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'));
  if (words.length === 0) return [{ text: line, on: false }];
  return line
    .split(new RegExp(`((?<![\\p{L}\\p{N}])(?:${words.join('|')}))`, 'giu'))
    .map((t, i) => ({ text: t, on: i % 2 === 1 }))
    .filter((p) => p.text !== '');
}

/**
 * The folding list. A part of a bigger page is not a row of its own, unless
 * the words in the box find it.
 */
export function sections(rows: GemRow[], found: Found[] | null = null): GemSection[] {
  // the best match first, then by title; the groups below keep this order
  const want = (found ?? rows.filter((r) => !r.part_of).map((row) => ({ row, rank: 0 })))
    .slice()
    .sort((a, b) => a.rank - b.rank || titleOf(a.row).localeCompare(titleOf(b.row)))
    .map((f) => f.row);
  return SECTIONS.flatMap(({ key, label }) => {
    const mine = want.filter((r) => sectionOf(r) === key);
    if (mine.length === 0) return [];
    const by: Record<string, GemRow[]> = {};
    for (const r of mine) (by[groupOf(r)] ??= []).push(r);
    const groups = Object.entries(by)
      .sort(([a], [b]) => a.localeCompare(b))
      .map(([g, rs]) => ({
        key: `${key}/${g}`,
        label: g,
        rows: rs,
      }));
    return [{ key, label, count: mine.length, groups }];
  });
}

export interface Heading {
  /** The element's id in the drawn page. */
  id: string;
  level: number;
  text: string;
  /** The thing this part is about, as kind/name. */
  page?: string;
}

const plain = (spans: Span[]) => spans.map((s) => (s.t === 'br' ? ' ' : s.text)).join('');

/** The headings of a page, for "On this page". `anchor` is what Markdown.svelte got. */
export function headings(body: string, anchor: string, parts: { page: string; title: string }[] = []): Heading[] {
  let next = 0;
  return blocks(body).flatMap((b: Block, i) => {
    if (b.t !== 'h') return [];
    const text = plain(b.spans);
    const h: Heading = { id: `${anchor}${i}`, level: b.level, text };
    // the parts come in the order of their headings
    const at = parts.findIndex((p, n) => n >= next && p.title.replace(/[`*]/g, '') === text);
    if (at >= 0) {
      h.page = parts[at]!.page;
      next = at + 1;
    }
    return [h];
  });
}

/** The colour of the dot before a status, by the group it is in; by heading id. */
export function statusDots(toc: Heading[]): Record<string, string> {
  return Object.fromEntries(
    toc.flatMap((h) => {
      const [, kind, status] = /^status\/([^.]+)\.(.+)$/.exec(h.page ?? '') ?? [];
      return kind && status ? [[h.id, statusGroup(kind, status) ?? 'backlog']] : [];
    }),
  );
}

/** The text to draw: its title is drawn above it, and links to other pages are made addresses here. */
export function readable(body: string): string {
  return body
    .replace(/^\s*# [^\n]*(\n|$)/, '')
    .replace(/\]\(\.\.\/([A-Za-z0-9._-]{1,100})\/([A-Za-z0-9._-]{1,100})\.md(?:#[^)\s]*)?\)/g, '](/help?p=$1/$2)');
}

const OPEN_KEY = 'flynnos-gem-open';

/** The sections and groups left open on this device. None the first time. */
export function loadOpen(): string[] {
  try {
    const v: unknown = JSON.parse(localStorage.getItem(OPEN_KEY) ?? '[]');
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string').slice(0, 200) : [];
  } catch {
    return [];
  }
}

export function saveOpen(keys: string[]) {
  try {
    localStorage.setItem(OPEN_KEY, JSON.stringify(keys));
  } catch {
    // no storage (private mode): it lasts for this page only
  }
}

const RECENT_KEY = 'flynnos-gem-recent';
const MAX_RECENT = 6;

/** The pages opened last on this device, newest first, as kind/name. */
export function loadRecent(): string[] {
  try {
    const v: unknown = JSON.parse(localStorage.getItem(RECENT_KEY) ?? '[]');
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string').slice(0, MAX_RECENT) : [];
  } catch {
    return [];
  }
}

/** Puts a page at the front; returns the new list. */
export function addRecent(list: string[], key: string): string[] {
  const next = [key, ...list.filter((k) => k !== key)].slice(0, MAX_RECENT);
  try {
    localStorage.setItem(RECENT_KEY, JSON.stringify(next));
  } catch {
    // no storage (private mode): it lasts for this page only
  }
  return next;
}
