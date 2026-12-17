// Marks on a page of text: where is each one (FT-716). Pure functions, no DOM,
// and nothing here knows about GEM: a page is a list of Markdown blocks, a
// target is any string, so the Codex can use it later.
//
// The page's plain text is made once from its blocks (`layoutOf`): every piece
// of text (a paragraph, a list item, a table cell, a heading) is written one
// after another with a single space between pieces, and every run of white
// space is one space. A mark's place is a pair of offsets into that text.
// The same text is what the Markdown component draws and what a selection is
// turned back into, so the three always agree.

import type { Block, Span } from './markdown';

/** One piece of text as drawn: where it starts in the page text, and the text (white space made plain). */
export interface Leaf {
  o: number;
  t: string;
}

export interface Layout {
  /** The page's plain text. */
  text: string;
  /** The leaves of each group of spans (a paragraph, an item, a cell), by `groupKey`; null for a line break. */
  groups: Map<string, (Leaf | null)[]>;
  /** Each heading with where its text starts, in order. */
  heads: { o: number; title: string }[];
}

/** The key of a group of spans: block, then item or row and cell. `h` is a table's head row. */
export const groupKey = (block: number, a?: number | 'h', b?: number): string => [block, a, b].filter((x) => x !== undefined).join('.');

const plain = (s: string) => s.replace(/\s+/g, ' ');

/** The page text of a list of blocks. A code block is left out: it is not marked. */
export function layoutOf(list: Block[]): Layout {
  let text = '';
  const groups = new Map<string, (Leaf | null)[]>();
  const heads: { o: number; title: string }[] = [];

  const add = (raw: string): Leaf => {
    let t = plain(raw);
    if (t.startsWith(' ') && (text === '' || text.endsWith(' '))) t = t.slice(1);
    const leaf = { o: text.length, t };
    text += t;
    return leaf;
  };
  const gap = () => {
    if (text !== '' && !text.endsWith(' ')) text += ' ';
  };
  const group = (key: string, spans: Span[]) => {
    groups.set(
      key,
      spans.map((s) => (s.t === 'br' ? (gap(), null) : add(s.text))),
    );
    gap();
  };

  list.forEach((b, i) => {
    if (b.t === 'h') {
      heads.push({ o: text.length, title: plain(b.spans.map((s) => (s.t === 'br' ? ' ' : s.text)).join('')).trim() });
      group(groupKey(i), b.spans);
    } else if (b.t === 'p' || b.t === 'quote') group(groupKey(i), b.spans);
    else if (b.t === 'ul' || b.t === 'ol') b.items.forEach((it, j) => group(groupKey(i, j), it));
    else if (b.t === 'table') {
      b.head.forEach((c, j) => group(groupKey(i, 'h', j), c));
      b.rows.forEach((r, k) => r.forEach((c, j) => group(groupKey(i, k, j), c)));
    }
  });
  return { text, groups, heads };
}

/** The heading a place is under: the last one that starts at or before it. */
export function sectionAt(l: Layout, o: number): string {
  let at = '';
  for (const h of l.heads) {
    if (h.o > o) break;
    at = h.title;
  }
  return at;
}

// ---- making a mark from a selection ----

/** What is stored with a piece of marked text. */
export interface Anchor {
  quote: string;
  before: string;
  after: string;
  section: string;
}

export const MAX_QUOTE = 1000;
export const MAX_AROUND = 120;
export const MAX_SECTION = 200;

/** Pulls a place in from both ends until it starts and ends on a letter. Null when nothing is left. */
export function trimmed(l: Layout, start: number, end: number): [number, number] | null {
  let a = Math.max(0, start);
  let b = Math.min(l.text.length, end);
  while (a < b && l.text[a] === ' ') a++;
  while (b > a && l.text[b - 1] === ' ') b--;
  return a < b ? [a, b] : null;
}

/** The first `n` units of a text, never ending in half of a surrogate pair (an emoji, say). */
export function head(s: string, n: number): string {
  let out = s.slice(0, n);
  if (out.length < s.length && /[\ud800-\udbff]$/.test(out)) out = out.slice(0, -1);
  return out;
}

/** The last `n` units of a text, never starting in half of a surrogate pair. */
export function tail(s: string, n: number): string {
  let out = n >= s.length ? s : s.slice(s.length - n);
  if (out.length < s.length && /^[\udc00-\udfff]/.test(out)) out = out.slice(1);
  return out;
}

export function anchorOf(l: Layout, start: number, end: number): Anchor {
  return {
    quote: l.text.slice(start, end),
    before: tail(l.text.slice(0, start), MAX_AROUND),
    after: head(l.text.slice(end), MAX_AROUND),
    section: head(sectionAt(l, start), MAX_SECTION),
  };
}

// ---- finding the place again ----

/** What is needed of a stored mark to find it. */
export interface Findable {
  quote: string | null;
  before: string | null;
  after: string | null;
  section: string | null;
}

export type Place = { ok: true; start: number; end: number } | { ok: false; why: 'gone' | 'many' };

/** How many letters of the words before and after still sit around this candidate. */
function around(text: string, start: number, end: number, m: Findable): number {
  const b = plain(m.before ?? '').trimEnd();
  const a = plain(m.after ?? '').trimStart();
  const left = text.slice(Math.max(0, start - b.length - 1), start).trimEnd();
  const right = text.slice(end, end + a.length + 1).trimStart();
  let n = 0;
  while (n < b.length && n < left.length && b[b.length - 1 - n] === left[left.length - 1 - n]) n++;
  let k = 0;
  while (k < a.length && k < right.length && a[k] === right[k]) k++;
  return n + k;
}

/** Several places: the best must have this many more matching letters around it than the next, or it is no choice at all. */
export const LEAD = 6;

/**
 * Where a mark is on this page. The quote must be on the page. One match: that
 * is the place. Several: the one the words around it clearly favour (a lead of
 * `LEAD` letters over the next); otherwise the answer is "many", never a guess.
 */
export function place(l: Layout, m: Findable): Place {
  const q = plain(m.quote ?? '').trim();
  if (q === '') return { ok: false, why: 'gone' };
  const at: number[] = [];
  for (let i = l.text.indexOf(q); i >= 0; i = l.text.indexOf(q, i + 1)) at.push(i);
  if (at.length === 0) return { ok: false, why: 'gone' };
  const one = (i: number): Place => ({ ok: true, start: i, end: i + q.length });
  if (at.length === 1) return one(at[0]!);
  const scored = at.map((i) => ({ i, n: around(l.text, i, i + q.length, m) })).sort((x, y) => y.n - x.n);
  const top = scored[0]!;
  return top.n - scored[1]!.n >= LEAD ? one(top.i) : { ok: false, why: 'many' };
}

// ---- drawing ----

export type Style = 'yellow' | 'green' | 'blue' | 'bold' | 'underline' | 'note' | 'page_note' | 'star';

/** A mark with a place, ready to draw. */
export interface Drawn {
  id: string;
  style: Style;
  start: number;
  end: number;
  /** The number of its note in the margin, from 1, when it has one. */
  n: number | null;
  /** When it was made: where marks overlap, the newest colour is the one seen. */
  t: number;
}

/** A stretch of a leaf, with the marks over it. */
export interface Piece {
  t: string;
  /** The classes of the span, or '' for plain text. */
  cls: string;
  /** The ids of the marks over it, newest last. */
  ids: string;
  /** Put the note number of this mark after the piece. */
  num: { n: number; id: string } | null;
}

const CLASS: Partial<Record<Style, string>> = { yellow: 'y', green: 'g', blue: 'b', bold: 's', underline: 'u', note: 'n' };

/** The pieces of every leaf a mark touches. Leaves with no mark are not in the map. */
export function drawPlan(l: Layout, marks: Drawn[]): Map<Leaf, Piece[]> {
  const out = new Map<Leaf, Piece[]>();
  if (marks.length === 0) return out;
  marks = marks.slice().sort((a, b) => a.t - b.t);
  const leaves: Leaf[] = [];
  for (const g of l.groups.values()) for (const x of g) if (x && x.t !== '') leaves.push(x);
  leaves.sort((a, b) => a.o - b.o);
  // the first leaf that ends after a place (binary search)
  const first = (o: number) => {
    let lo = 0;
    let hi = leaves.length;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (leaves[mid]!.o + leaves[mid]!.t.length <= o) lo = mid + 1;
      else hi = mid;
    }
    return lo;
  };
  const over = new Map<Leaf, Drawn[]>();
  for (const m of marks) {
    for (let i = first(m.start); i < leaves.length && leaves[i]!.o < m.end; i++) {
      const x = leaves[i]!;
      const list = over.get(x);
      if (list) list.push(m);
      else over.set(x, [m]);
    }
  }
  for (const [leaf, ms] of over) {
    const cuts = new Set<number>([0, leaf.t.length]);
    for (const m of ms) {
      cuts.add(Math.min(leaf.t.length, Math.max(0, m.start - leaf.o)));
      cuts.add(Math.min(leaf.t.length, Math.max(0, m.end - leaf.o)));
    }
    const at = [...cuts].sort((a, b) => a - b);
    const pieces: Piece[] = [];
    for (let k = 0; k + 1 < at.length; k++) {
      const a = leaf.o + at[k]!;
      const b = leaf.o + at[k + 1]!;
      const here = ms.filter((m) => m.start <= a && m.end >= b);
      const cls = new Set<string>();
      let colour = '';
      for (const m of here) {
        const c = CLASS[m.style];
        // the newest colour wins; the other styles add up
        if (c === 'y' || c === 'g' || c === 'b') colour = c;
        else if (c) cls.add(c);
      }
      if (colour) cls.add(colour);
      const ends = ms.filter((m) => m.end === b && m.n !== null).at(-1);
      pieces.push({
        t: leaf.t.slice(at[k], at[k + 1]),
        cls: here.length > 0 ? ['mk', ...cls].join(' ') : '',
        ids: here.map((m) => m.id).join(' '),
        num: ends ? { n: ends.n!, id: ends.id } : null,
      });
    }
    out.set(leaf, pieces);
  }
  return out;
}
