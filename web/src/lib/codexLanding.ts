// The Codex landing (Codex C3, FT-1030): the cards GET /api/v1/codex sends,
// and the narrowing the page does over them (area, facets, the "needs a
// look" picks). The search words go to the server (the Codex word search);
// `has:` words the server does not take (photos, PDFs, claims, sources
// differ, unchecked) are read here and applied as facets. Nothing is made
// up: every count is a count of cards the server sent (RL-16).
import { getJson } from './api';
import { sourcesDiffer } from './claims';
import type { ArticleApplies, ArticleClaim, ClaimMark } from './item';

export interface CardClaim {
  text: string;
  mark: ClaimMark | null;
  applies: ArticleApplies;
  source: string | null;
}

export interface Card {
  id: string;
  v: string;
  title: string | null;
  type: string;
  area: string | null;
  why: string | null;
  tags: string[];
  pinned: boolean;
  favorite: boolean;
  changed_since_pin?: string | null;
  updated: number;
  by: string;
  hero: { hex: string; name: string; caption: string | null } | null;
  photos: number;
  pdfs: number;
  files: number;
  claims: CardClaim[];
  review: 'checked' | 'unchecked' | null;
}

export interface Search {
  query: string;
  count: number;
  hits: { id: string; snippet: string | null }[];
  partial: boolean;
  ignored: string[] | null;
  searched_as_words: string[] | null;
}

export interface Landing {
  count: number;
  waiting_files: number;
  /** Stored files on nothing because they were taken off something. */
  removed_files: number;
  cards: Card[];
  search?: Search;
}

export function getLanding(q: string, signal?: AbortSignal): Promise<Landing> {
  const t = q.trim();
  return getJson<Landing>(t ? `/codex?q=${encodeURIComponent(t)}` : '/codex', signal);
}

/** The facets a card can be narrowed by (beyond area, type and tag). */
export type Has = 'photos' | 'pdf' | 'claims' | 'differ' | 'unchecked';
export const HAS: { value: Has; label: string }[] = [
  { value: 'photos', label: 'Has photos' },
  { value: 'pdf', label: 'Has a PDF' },
  { value: 'claims', label: 'Has claims' },
  { value: 'differ', label: 'Sources differ' },
  { value: 'unchecked', label: 'Not checked by you' },
];

/** `has:` words read here (the server's search takes only `has:file`). */
const HAS_WORDS: Record<string, Has> = {
  photo: 'photos',
  photos: 'photos',
  picture: 'photos',
  pictures: 'photos',
  pdf: 'pdf',
  pdfs: 'pdf',
  claims: 'claims',
  claim: 'claims',
  differ: 'differ',
  unchecked: 'unchecked',
};

/** Split the box: the words for the server, and the `has:` facets for the page. */
export function splitQuery(q: string): { words: string; has: Has[] } {
  const has: Has[] = [];
  const words: string[] = [];
  for (const w of q.split(/\s+/).filter(Boolean)) {
    const m = /^has:(.+)$/i.exec(w);
    const h = m ? HAS_WORDS[(m[1] ?? '').toLowerCase()] : undefined;
    if (h) {
      if (!has.includes(h)) has.push(h);
    } else words.push(w);
  }
  return { words: words.join(' '), has };
}

/** Does this card hold two claims about one fact that disagree (C2's test)? */
export function differs(c: Card): boolean {
  if (c.claims.length < 2) return false;
  return sourcesDiffer(c.claims.map((x): ArticleClaim => ({ ...x, at: null }))).length > 0;
}

/** Not read by Flynn since an agent changed it (the server's computed review state). */
export function isUnchecked(c: Card): boolean {
  return c.review === UNCHECKED;
}
const UNCHECKED = 'unchecked';

export function hasIt(c: Card, h: Has, differ: (c: Card) => boolean = differs): boolean {
  switch (h) {
    case 'photos':
      return c.photos > 0;
    case 'pdf':
      return c.pdfs > 0;
    case 'claims':
      return c.claims.length > 0;
    case 'differ':
      return differ(c);
    case 'unchecked':
      return isUnchecked(c);
  }
}

/** Is the card in this area (the area itself or under it)? */
export function inArea(c: Card, area: string): boolean {
  const a = c.area ?? 'unsorted';
  return a === area || a.startsWith(`${area}.`);
}

export interface AreaNode {
  /** The whole path, like `solar.eg4`. */
  path: string;
  /** The last part, like `eg4`. */
  name: string;
  n: number;
  kids: AreaNode[];
}

/** The area tree with counts; a sub-area counts in its parent too. */
export function areaTree(cards: readonly Card[]): AreaNode[] {
  const root: AreaNode = { path: '', name: '', n: 0, kids: [] };
  for (const c of cards) {
    let at = root;
    let path = '';
    for (const part of (c.area ?? 'unsorted').split('.')) {
      path = path ? `${path}.${part}` : part;
      let kid = at.kids.find((k) => k.name === part);
      if (!kid) {
        kid = { path, name: part, n: 0, kids: [] };
        at.kids.push(kid);
      }
      kid.n += 1;
      at = kid;
    }
  }
  const sort = (ns: AreaNode[]) => {
    ns.sort((a, b) => a.name.localeCompare(b.name));
    ns.forEach((k) => sort(k.kids));
  };
  sort(root.kids);
  return root.kids;
}

/** `[value, count]`, most first, then by name. */
export function counts(values: Iterable<string>): [string, number][] {
  const m = new Map<string, number>();
  for (const v of values) m.set(v, (m.get(v) ?? 0) + 1);
  return [...m.entries()].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]));
}

/** Each mark and how many claims on the card carry it, in the brief's order (only marks it has). */
export function markCounts(c: Card): { m: ClaimMark; n: number }[] {
  const ORDER: ClaimMark[] = ['source-says', 'flynn-saw', 'tested', 'disputed'];
  return ORDER.map((m) => ({ m, n: c.claims.filter((x) => x.mark === m).length })).filter((x) => x.n > 0);
}

/** The area as words: `solar.eg4` reads `solar › eg4`. */
export function areaWords(a: string | null): string {
  return (a ?? 'unsorted').split('.').join(' › ');
}
