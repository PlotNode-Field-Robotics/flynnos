// The word diff of the Codex history (C6, FT-1033): what changed between two
// versions of an article, field by field, word by word. Pure functions over
// the text the server sent; nothing here draws or invents a value (RL-16).
import type { ArticleClaim, ArticleFile, ArticleView } from './item';

/** One run of the diff: words both versions have, or only the new, or only the old. */
export interface Piece {
  t: 'same' | 'add' | 'del';
  s: string;
}

/** The most token pairs compared word by word; past it, lines; past that, whole. */
const MAX_CELLS = 2_000_000;

/** Words and the space between them, each its own token, so nothing is lost. */
function words(s: string): string[] {
  return s.match(/\s+|[^\s]+/g) ?? [];
}

/** Lines, each with its line break. */
function lines(s: string): string[] {
  return s.match(/[^\n]*\n|[^\n]+$/g) ?? [];
}

function push(out: Piece[], t: Piece['t'], s: string) {
  if (!s) return;
  const last = out[out.length - 1];
  if (last && last.t === t) last.s += s;
  else out.push({ t, s });
}

/** The longest common subsequence of two token lists, as pieces. */
function lcs(x: string[], y: string[], out: Piece[]) {
  const n = x.length;
  const m = y.length;
  // one row per token of x; Uint32 keeps a 2M-cell table near 8 MB
  const w = m + 1;
  const l = new Uint32Array((n + 1) * w);
  for (let i = n - 1; i >= 0; i--) {
    for (let j = m - 1; j >= 0; j--) {
      l[i * w + j] = x[i] === y[j] ? l[(i + 1) * w + j + 1]! + 1 : Math.max(l[(i + 1) * w + j]!, l[i * w + j + 1]!);
    }
  }
  let i = 0;
  let j = 0;
  while (i < n && j < m) {
    if (x[i] === y[j]) {
      push(out, 'same', x[i]!);
      i++;
      j++;
    } else if (l[(i + 1) * w + j]! >= l[i * w + j + 1]!) {
      push(out, 'del', x[i]!);
      i++;
    } else {
      push(out, 'add', y[j]!);
      j++;
    }
  }
  for (; i < n; i++) push(out, 'del', x[i]!);
  for (; j < m; j++) push(out, 'add', y[j]!);
}

/**
 * The word diff of two texts. The shared start and end are cut off first;
 * a middle too long to compare word by word is compared line by line, and
 * one too long even for that is shown as the old text out, the new text in.
 */
export function wordDiff(a: string, b: string): Piece[] {
  const out: Piece[] = [];
  if (a === b) {
    push(out, 'same', a);
    return out;
  }
  const split = (x: string[], y: string[], deeper: ((s: string) => string[]) | null) => {
    let p = 0;
    while (p < x.length && p < y.length && x[p] === y[p]) p++;
    let q = 0;
    while (q < x.length - p && q < y.length - p && x[x.length - 1 - q] === y[y.length - 1 - q]) q++;
    const xs = x.slice(p, x.length - q);
    const ys = y.slice(p, y.length - q);
    push(out, 'same', x.slice(0, p).join(''));
    if (xs.length * ys.length <= MAX_CELLS) lcs(xs, ys, out);
    else if (deeper) split(deeper(xs.join('')), deeper(ys.join('')), null);
    else {
      push(out, 'del', xs.join(''));
      push(out, 'add', ys.join(''));
    }
    push(out, 'same', x.slice(x.length - q).join(''));
  };
  const wa = words(a);
  const wb = words(b);
  if (wa.length * wb.length <= MAX_CELLS * 4) split(wa, wb, lines);
  else split(lines(a), lines(b), null);
  return out;
}

/** The text of an article version, as the diff reads it. */
export interface VersionText {
  title: string | null;
  article: ArticleView | Omit<ArticleView, 'versions'>;
}

/** One field that changed: its words, and the diff. */
export interface FieldDiff {
  field: string;
  label: string;
  pieces: Piece[];
}

const applies = (a: { model?: string; hw_rev?: string; firmware?: string }) =>
  [a.model, a.hw_rev && `rev ${a.hw_rev}`, a.firmware && `firmware ${a.firmware}`].filter(Boolean).join(', ');

/** A claim as one line of text: its mark, its words, what it applies to, its source. */
export function claimLine(c: ArticleClaim): string {
  const ap = applies(c.applies);
  return `[${c.mark ?? 'unmarked'}] ${c.text}${ap ? ` (${ap})` : ''}${c.source ? ` (source: ${c.source})` : ''}`;
}

/** A file as one line: its name and the start of its hash, so a new version of it shows. */
export function fileLine(f: Pick<ArticleFile, 'name' | 'blob'>): string {
  const hex = /([0-9a-f]{64})$/.exec(f.blob)?.[1] ?? '';
  return `${f.name} (${hex.slice(0, 8) || 'no file'})`;
}

/** The fields the history compares, in the order the page shows them. */
function parts(v: VersionText): { field: string; label: string; text: string }[] {
  const a = v.article;
  const list = (xs: readonly string[]) => xs.join(', ');
  return [
    { field: 'title', label: 'Title', text: v.title ?? '' },
    { field: 'type', label: 'Type', text: a.type },
    { field: 'area', label: 'Area', text: a.area ?? '' },
    { field: 'why', label: 'Why', text: a.why ?? '' },
    { field: 'tags', label: 'Tags', text: list(a.tags) },
    { field: 'applies', label: 'Applies to', text: applies(a.applies) },
    { field: 'body', label: 'Text', text: a.body ?? '' },
    { field: 'notes', label: 'Notes', text: a.notes ?? '' },
    { field: 'need', label: 'Needs', text: list(a.need) },
    { field: 'claims', label: 'Claims', text: a.claims.map((c) => `${claimLine(c)}\n`).join('') },
    { field: 'files', label: 'Files', text: a.files.map((f) => `${fileLine(f)}\n`).join('') },
  ];
}

/** What changed from `from` to `to`, field by field; a field that reads the same is left out. */
export function fieldDiffs(from: VersionText, to: VersionText): FieldDiff[] {
  const b = new Map(parts(to).map((p) => [p.field, p]));
  const out: FieldDiff[] = [];
  for (const p of parts(from)) {
    const q = b.get(p.field);
    if (!q || q.text === p.text) continue;
    out.push({ field: p.field, label: p.label, pieces: wordDiff(p.text, q.text) });
  }
  return out;
}

/** How many words were added and taken out, for a one-line summary. */
export function counts(pieces: readonly Piece[]): { add: number; del: number } {
  let add = 0;
  let del = 0;
  for (const p of pieces) {
    const n = (p.s.match(/[^\s]+/g) ?? []).length;
    if (p.t === 'add') add += n;
    else if (p.t === 'del') del += n;
  }
  return { add, del };
}
