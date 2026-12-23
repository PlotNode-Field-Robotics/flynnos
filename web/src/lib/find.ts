// Searching the local index. Pure functions: no network, no DOM.
//
// Prefixes (a reading of the design, kept deliberately few):
//   `>`   commands only
//   `t:`  tickets only (ids FT-n)
//   `n:`  notes only (Codex articles)
// Anything else is a plain search over id, title, tags, kind and status; every
// word typed must match somewhere.

import type { IndexItem } from './localIndex.svelte';

export type Scope = 'all' | 'commands' | 'tickets' | 'notes';

export interface Parsed {
  scope: Scope;
  /** The text after the prefix, trimmed. */
  text: string;
}

export function parseQuery(raw: string): Parsed {
  const s = raw.trimStart();
  if (s.startsWith('>')) return { scope: 'commands', text: s.slice(1).trim() };
  const m = /^([tn]):/i.exec(s);
  if (m) return { scope: m[1]!.toLowerCase() === 't' ? 'tickets' : 'notes', text: s.slice(m[0].length).trim() };
  return { scope: 'all', text: s.trim() };
}

function inScope(i: IndexItem, scope: Scope): boolean {
  if (scope === 'tickets') return /^FT-\d+$/i.test(i.id);
  if (scope === 'notes') return i.kind === 'article';
  return scope === 'all';
}

function scoreWord(i: IndexItem, w: string): number {
  let s = 0;
  if (i.lc.id === w) s = Math.max(s, 100);
  else if (i.lc.id.startsWith(w)) s = Math.max(s, 60);
  if (i.lc.title.split(/[^\p{L}\p{N}]+/u).some((t) => t.startsWith(w))) s = Math.max(s, 40);
  else if (i.lc.title.includes(w)) s = Math.max(s, 25);
  if (i.lc.tags.includes(w)) s = Math.max(s, 30);
  else if (i.lc.tags.some((t) => t.startsWith(w))) s = Math.max(s, 15);
  if (i.lc.kind === w || i.lc.status === w) s = Math.max(s, 8);
  return s;
}

/** The best matches first; an item that misses any word is left out. */
export function searchItems(items: IndexItem[], parsed: Parsed, limit = 12): IndexItem[] {
  if (parsed.scope === 'commands') return [];
  const words = parsed.text.toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return [];
  const hits: [number, IndexItem][] = [];
  for (const i of items) {
    if (!inScope(i, parsed.scope)) continue;
    let total = 0;
    for (const w of words) {
      const s = scoreWord(i, w);
      if (s === 0) {
        total = 0;
        break;
      }
      total += s;
    }
    if (total > 0) hits.push([total, i]);
  }
  hits.sort((a, b) => b[0] - a[0] || (b[1].updated ?? 0) - (a[1].updated ?? 0) || a[1].id.localeCompare(b[1].id));
  return hits.slice(0, limit).map((h) => h[1]);
}

/** `2026-12-09`, the day on this device's clock (not UTC's, FT-1526), or null. */
export function day(ms: number | null): string | null {
  if (ms === null) return null;
  const d = new Date(ms);
  const two = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}`;
}
