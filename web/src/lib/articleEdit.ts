// The Codex edit view's data rules (Codex C9, FT-1036): what a draft holds,
// how it is checked, the one update op a save sends, and how a save that
// met a newer version is sorted field by field. No Svelte here, so the
// rules read in one place.

import type { ArticleApplies, ArticleClaim, ClaimMark, ItemResponse } from './item';

/** The fields the edit view writes. Notes, tags and the rest stay with Claude. */
export const EDIT_FIELDS = ['title', 'why', 'body', 'claims'] as const;
export type EditField = (typeof EDIT_FIELDS)[number];

/** The schema's limits (crates/flynnos-codex/src/kinds.rs), checked before a save. */
export const LIMITS = { title: 160, why: 400, body: 64 * 1024, claims: 100, text: 1000, source: 300, model: 80, hw_rev: 40, firmware: 40 } as const;

/** One claim as the editor holds it: every box a plain string. */
export interface DraftClaim {
  /** The server's stable id; absent on a claim added here (the server numbers it). */
  id?: string;
  text: string;
  mark: ClaimMark;
  source: string;
  model: string;
  hw_rev: string;
  firmware: string;
  /** Kept as it was; the editor does not change it. */
  at?: number;
}

export interface Draft {
  title: string;
  why: string;
  body: string;
  claims: DraftClaim[];
}

/** What the page shows of the article, as a draft. Null for an item that is not an article. */
export function draftOf(item: ItemResponse): Draft | null {
  const a = item.article;
  if (!a) return null;
  return {
    title: item.title ?? '',
    why: a.why ?? '',
    body: a.body ?? '',
    claims: a.claims.map(draftClaim),
  };
}

function draftClaim(c: ArticleClaim): DraftClaim {
  const d: DraftClaim = {
    text: c.text,
    // a stored mark is always one of the four; the page says null only for one that is not
    mark: c.mark ?? 'source-says',
    source: c.source ?? '',
    model: c.applies.model ?? '',
    hw_rev: c.applies.hw_rev ?? '',
    firmware: c.applies.firmware ?? '',
  };
  if (c.id) d.id = c.id;
  if (typeof c.at === 'number') d.at = c.at;
  return d;
}

/** A new, empty claim. */
export function newClaim(): DraftClaim {
  return { text: '', mark: 'source-says', source: '', model: '', hw_rev: '', firmware: '' };
}

/** A claim as the server stores it: blanks dropped, words trimmed. */
export function storedClaim(c: DraftClaim): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  if (c.id) out.id = c.id;
  out.text = c.text.trim();
  out.mark = c.mark;
  const applies: ArticleApplies = {};
  for (const k of ['model', 'hw_rev', 'firmware'] as const) if (c[k].trim()) applies[k] = c[k].trim();
  if (Object.keys(applies).length) out.applies = applies;
  if (c.source.trim()) out.source = c.source.trim();
  if (c.at !== undefined) out.at = c.at;
  return out;
}

/** A field's value as it would be stored, for comparing two drafts. */
export function stored(d: Draft, f: EditField): unknown {
  if (f === 'claims') return d.claims.map(storedClaim);
  if (f === 'body') return d.body;
  return d[f].trim();
}

export function same(a: Draft, b: Draft, f: EditField): boolean {
  return JSON.stringify(stored(a, f)) === JSON.stringify(stored(b, f));
}

/** The fields the draft changed from `base`. */
export function changed(base: Draft, draft: Draft): EditField[] {
  return EDIT_FIELDS.filter((f) => !same(base, draft, f));
}

const chars = (s: string) => [...s].length;

/** What is wrong with the draft, by field (`claims.2.text`), in plain words. Empty: it can be saved. */
export function problems(d: Draft): Record<string, string> {
  const p: Record<string, string> = {};
  if (!d.title.trim()) p.title = 'An article needs a title.';
  else if (chars(d.title.trim()) > LIMITS.title) p.title = `At most ${LIMITS.title} characters.`;
  if (chars(d.why.trim()) > LIMITS.why) p.why = `At most ${LIMITS.why} characters.`;
  if (chars(d.body) > LIMITS.body) p.body = `At most ${LIMITS.body} characters.`;
  if (d.claims.length > LIMITS.claims) p.claims = `At most ${LIMITS.claims} claims.`;
  d.claims.forEach((c, i) => {
    if (!c.text.trim()) p[`claims.${i}.text`] = 'Say what is claimed, or remove the claim.';
    else if (chars(c.text.trim()) > LIMITS.text) p[`claims.${i}.text`] = `At most ${LIMITS.text} characters.`;
    if (chars(c.source.trim()) > LIMITS.source) p[`claims.${i}.source`] = `At most ${LIMITS.source} characters.`;
    for (const k of ['model', 'hw_rev', 'firmware'] as const) {
      if (chars(c[k].trim()) > LIMITS[k]) p[`claims.${i}.${k}`] = `At most ${LIMITS[k]} characters.`;
    }
  });
  return p;
}

/**
 * The one update op a save sends: only the changed fields, pinned to the
 * version the draft started from. An emptied optional field is unset. Null
 * when nothing changed.
 */
export function saveOp(id: string, v: string, base: Draft, draft: Draft): Record<string, unknown> | null {
  const fields = changed(base, draft);
  if (!fields.length) return null;
  const set: Record<string, unknown> = {};
  const unset: string[] = [];
  for (const f of fields) {
    const value = stored(draft, f);
    const empty = Array.isArray(value) ? value.length === 0 : value === '';
    if (empty && f !== 'title') unset.push(f);
    else set[f] = value;
  }
  const op: Record<string, unknown> = { op: 'update', id, expected_version: v };
  if (Object.keys(set).length) op.set = set;
  if (unset.length) op.unset = unset;
  return op;
}

/**
 * A save met a newer version (`theirs`). Every field only they changed is
 * taken into the draft; every field both changed is a conflict for Flynn
 * to settle. The draft's own changes to other fields stay.
 */
export function rebase(base: Draft, draft: Draft, theirs: Draft): { draft: Draft; taken: EditField[]; conflicts: EditField[] } {
  const next: Draft = { ...draft, claims: [...draft.claims] };
  const taken: EditField[] = [];
  const conflicts: EditField[] = [];
  for (const f of EDIT_FIELDS) {
    if (same(base, theirs, f)) continue;
    if (same(base, draft, f) || same(draft, theirs, f)) {
      take(next, theirs, f);
      taken.push(f);
    } else {
      conflicts.push(f);
    }
  }
  return { draft: next, taken, conflicts };
}

/** Put their value of one field into the draft. */
export function take(d: Draft, theirs: Draft, f: EditField) {
  if (f === 'claims') d.claims = theirs.claims.map((c) => ({ ...c }));
  else d[f] = theirs[f];
}

/** A field's name in plain words. */
export const LABEL: Record<EditField, string> = { title: 'Title', why: 'Why it is kept', body: 'Text', claims: 'Claims' };
