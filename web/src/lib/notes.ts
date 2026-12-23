// Notes (FT-863, F-085): the calls behind the Notes screen and the "Notes
// about this" section. Reads are GET /api/v1/notes and /api/v1/notes/<id>;
// every write goes through the command route like any other change. The
// server works out who wrote a note (`author`): nothing here names a writer,
// and the page never edits an agent's words into Flynn's or the other way
// round (RL-18). Only Flynn pins; the server refuses anyone else.

import { getJson, postJson, confirmed, Unconfirmed } from './api';
import { apply, applyOnce, newKey, plan, Unpromised } from './bulk';
import type { CommandEnvelope } from './types';

export type Who = 'all' | 'mine' | 'agents' | 'for_me';

/** The filter chips, in order. */
export const WHO_CHIPS: { value: Who; label: string }[] = [
  { value: 'all', label: 'All' },
  { value: 'mine', label: 'Mine' },
  { value: 'agents', label: 'Agents' },
  { value: 'for_me', label: 'For me' },
];

export interface NoteRef {
  id: string;
  kind: string;
  title: string | null;
  /** The link record (`LK-n`): what an unlink names. */
  link: string;
}

export interface NoteRow {
  id: string;
  /** What an update sends back as `expected_version`. */
  v: string;
  title: string | null;
  first_line: string;
  preview: string;
  tags: string[];
  pinned: boolean;
  archived: boolean;
  for: string | null;
  label: string | null;
  source: string | null;
  /** `flynn`, or the agent that wrote it. Set by the server. */
  author: string;
  /** Flynn wrote it. */
  mine: boolean;
  ticks: { done: number; all: number };
  photos: number;
  about: NoteRef[];
  created_ms: number;
  updated_ms: number;
}

export interface NoteFile {
  link: string;
  hash: string;
  filename: string;
  caption: string | null;
  size: number;
  mime: string;
  inline: boolean;
  forgotten?: { at: number };
}

export interface Note extends NoteRow {
  body: string;
  attachments: NoteFile[];
  versions: number;
  notes_about: NoteRow[];
  /** Tickets made from its lines (FT-866); missing from an older server. */
  sparked?: Sparked[];
}

/** A ticket made from a note line: a `sparked` link, with the line it quotes. */
export interface Sparked {
  id: string;
  kind: string;
  title: string | null;
  status: string | null;
  /** The note line, as it was when the ticket was made; null when the link quotes none. */
  quote: string | null;
  link: string;
}

export interface NoteList {
  count: number;
  truncated: boolean;
  notes: NoteRow[];
  tags: { tag: string; count: number }[];
}

export interface ListQuery {
  who?: Who;
  tag?: string;
  about?: string;
  q?: string;
  archived?: boolean;
}

export function getNotes(q: ListQuery, signal?: AbortSignal): Promise<NoteList> {
  const p = new URLSearchParams();
  if (q.who && q.who !== 'all') p.set('who', q.who);
  if (q.tag) p.set('tag', q.tag);
  if (q.about) p.set('about', q.about);
  const words = q.q?.trim();
  if (words) p.set('q', words.slice(0, 100));
  if (q.archived) p.set('archived', '1');
  const s = p.toString();
  return getJson<NoteList>(`/notes${s ? `?${s}` : ''}`, signal);
}

export function getNote(id: string, signal?: AbortSignal): Promise<Note> {
  return getJson<Note>(`/notes/${encodeURIComponent(id)}`, signal);
}

/** The words a note goes by: its title, else its first line. */
export function heading(n: Pick<NoteRow, 'title' | 'first_line'>): string {
  return n.title?.trim() || n.first_line || 'Untitled note';
}

/** Who wrote it, in a few words: "Flynn", or "Agent: <name>". */
export function byWords(n: Pick<NoteRow, 'mine' | 'author'>): string {
  return n.mine ? 'Flynn' : `Agent: ${n.author}`;
}

/**
 * A new note of Flynn's: plan, then apply. `about` links it to an item.
 * Resolves with the new note's id.
 */
export async function createNote(body: string, tags: string[], about: string | null, source: 'portal' | 'capture' = 'portal'): Promise<string> {
  const fields: Record<string, unknown> = { body, source, label: 'owner' };
  if (tags.length > 0) fields.tags = tags;
  const op: Record<string, unknown> = { op: 'create', kind: 'note', fields };
  if (about) op.links = [{ type: 'about', to: about }];
  const r = await applyOnce([op], 'wrote a note in the Portal');
  const made = Array.isArray(r.created) ? r.created.find((x): x is string => typeof x === 'string' && x.startsWith('NT-')) : undefined;
  if (!made) throw new Error('no note id came back');
  return made;
}

/** One guarded change of a note's fields, applied at once. Resolves with the new version. */
export async function updateNote(id: string, v: string, set: Record<string, unknown>, unset: string[] = []): Promise<void> {
  const op: Record<string, unknown> = { op: 'update', id, expected_version: v };
  if (Object.keys(set).length > 0) op.set = set;
  if (unset.length > 0) op.unset = unset;
  const env: CommandEnvelope = { v: 1, mode: 'apply', ops: [op], idempotency_key: newKey(), reason: 'changed a note in the Portal' };
  try {
    await confirmed(postJson<unknown>('/command', env));
  } catch (e) {
    // the next try has a new key: the version pin stops a second write, but no promise is made here
    throw e instanceof Unconfirmed ? new Unpromised() : e;
  }
}

/**
 * Make a ticket from one line of a note (FT-866): one plan creates the task
 * with `origin_note` and links the note to it with `sparked`, the anchor
 * quoting the line. The note's own text is not touched. Resolves with the
 * new ticket's id.
 */
export async function makeTicket(noteId: string, subject: string, line: string): Promise<string> {
  const ops = [
    { op: 'create', kind: 'task', as: '$t', fields: { subject, origin_note: noteId } },
    { op: 'link', from: noteId, type: 'sparked', to: '$t', anchor: { quote: line } },
  ];
  const r = await applyOnce(ops, 'made a ticket from a note line in the Portal');
  const made = Array.isArray(r.created) ? r.created.find((x): x is string => typeof x === 'string' && x.startsWith('FT-')) : undefined;
  if (!made) throw new Error('no ticket id came back');
  return made;
}

/** The ticket made from this line, if any: the quote matches the line, or the same box whatever its mark. */
export function sparkedFor(made: Sparked[] | undefined, line: string): Sparked | undefined {
  const l = line.trim();
  return (made ?? []).find((s) => {
    if (!s.quote) return false;
    const q = s.quote.trim();
    return q === l || (isTick(q) && isTick(l) && tickText(q).trim() === tickText(l).trim());
  });
}

/** Link the note to an item it is about. */
export async function linkAbout(id: string, to: string): Promise<void> {
  const p = await plan([{ op: 'link', from: id, type: 'about', to }], 'linked a note in the Portal');
  await apply(p.planId, 'linked a note in the Portal');
}

/** Take an about link away. */
export async function unlinkAbout(link: string): Promise<void> {
  const p = await plan([{ op: 'unlink', link }], 'unlinked a note in the Portal');
  await apply(p.planId, 'unlinked a note in the Portal');
}

const BOX = /^(\s*[-*] \[)([ xX])(\].*)$/;

/** Is this line a tick box? */
export function isTick(line: string): boolean {
  return BOX.test(line);
}

/** Is this tick-box line ticked? */
export function ticked(line: string): boolean {
  return /^\s*[-*] \[[xX]\]/.test(line);
}

/** The words after a tick box. */
export function tickText(line: string): string {
  return line.replace(/^\s*[-*] \[[ xX]\]\s?/, '');
}

/** The body with tick box `line` (0-based line number) flipped; nothing else changes. */
export function flipTick(body: string, line: number): string {
  const lines = body.split('\n');
  const m = BOX.exec(lines[line] ?? '');
  if (!m) return body;
  lines[line] = `${m[1]}${m[2] === ' ' ? 'x' : ' '}${m[3]}`;
  return lines.join('\n');
}

export type Piece = { t: 'md'; text: string } | { t: 'tick'; line: number; done: boolean; text: string; raw: string };

/** The body cut into runs of Markdown and single tick-box lines, in order. */
export function pieces(body: string): Piece[] {
  const out: Piece[] = [];
  let run: string[] = [];
  const flush = () => {
    if (run.some((l) => l.trim())) out.push({ t: 'md', text: run.join('\n') });
    run = [];
  };
  body.split('\n').forEach((l, i) => {
    if (isTick(l)) {
      flush();
      out.push({ t: 'tick', line: i, done: ticked(l), text: tickText(l), raw: l });
    } else run.push(l);
  });
  flush();
  return out;
}

const day = new Intl.DateTimeFormat(undefined, { month: 'short', day: 'numeric' });
const time = new Intl.DateTimeFormat(undefined, { hour: 'numeric', minute: '2-digit' });

/** "today 10:42", "yesterday", or "Dec 14". */
export function whenWords(ms: number, now = Date.now()): string {
  const d = new Date(ms);
  const n = new Date(now);
  const sameDay = (a: Date, b: Date) => a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate();
  if (sameDay(d, n)) return `today ${time.format(d)}`;
  const y = new Date(now - 86_400_000);
  if (sameDay(d, y)) return 'yesterday';
  return day.format(d);
}

// A draft the sign-in page took off the screen (FT-1803). It waits in this
// tab's sessionStorage only, is never sent anywhere, and is removed when it is
// put back (or on signing out on purpose).

const HELD_KEY = 'flynnos.notes.draft';

export interface HeldDraft {
  /** The note being edited, or null for a new one. */
  id: string | null;
  body: string;
  /** The tags box as typed, and what a new note's box started with. */
  tags: string;
  newTags: string;
  /** What the editor started from (an edit only): a later save is compared with it. */
  base: { body: string; tags: string[] } | null;
}

export function holdDraft(d: HeldDraft) {
  try {
    sessionStorage.setItem(HELD_KEY, JSON.stringify(d));
  } catch {
    // storage is off or full: the draft cannot be held
  }
}

export function dropHeldDraft() {
  try {
    sessionStorage.removeItem(HELD_KEY);
  } catch {
    // storage is off: nothing was held
  }
}

/** The held draft of this note (null: a new one), removed as it is handed over. */
export function takeDraft(id: string | null): HeldDraft | null {
  try {
    const d = JSON.parse(sessionStorage.getItem(HELD_KEY) ?? 'null') as HeldDraft | null;
    if (!d || d.id !== id) return null;
    dropHeldDraft();
    return d;
  } catch {
    return null;
  }
}
