// The GEM list, which folds by section (FT-706): what goes in which section,
// the words on a row, and which sections are open on this device.

import type { Block, Span } from './markdown';
import { blocks } from './markdown';
import type { GemRow } from './gem';
import { filterRows } from './gem';
import { screenOf } from './router.svelte';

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
    const label = screenOf(row.id)?.label ?? screenOf(row.id)?.title;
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

/**
 * The folding list. A part of a bigger page is not a row of its own, unless
 * the filter finds it.
 */
export function sections(rows: GemRow[], text: string): GemSection[] {
  const filtering = text.trim() !== '';
  const want = filtering ? filterRows(rows, text) : rows.filter((r) => !r.part_of);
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
        rows: rs.sort((a, b) => titleOf(a).localeCompare(titleOf(b))),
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
