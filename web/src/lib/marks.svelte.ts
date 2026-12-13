// Flynn's marks: highlights, notes and favourites on a page (FT-716).
//
// The server keeps each mark as a record of its own (GET /api/v1/marks, and
// writes through POST /api/v1/command). This file holds the list and the
// writes. It knows pages only as a `target` string (GEM today is
// `gem:<kind>/<name>`), so the Codex can use it later.
//
// A change is put on this device first, then sent, like a capture
// (lib/captureQueue.svelte.ts): a reload, a crash or a dead connection cannot
// lose it. What the person sees is the server's list with the unsent changes
// laid over it. Changes go one at a time, oldest first, each with the
// idempotency key it was made with, so a lost answer never makes a second mark.
//
//   - an answer of 200, or "replayed": done;
//   - unreachable, 5xx, 408, 429 or 401: kept, waiting; the pass stops. It is
//     tried again when the browser is online, after a short wait, or on
//     "Try again". A 401 does not clear anything: only the person signing out
//     does, after a warning;
//   - 409 or 412 on a change or a delete (the mark was changed on another
//     device): the list is read again. Words typed in a note are never thrown
//     away: when the note differs, both are kept and the person chooses;
//   - any other 4xx: kept, marked refused with the reason.
//
// Several edits to one mark that was not sent yet become one entry. An entry
// that may already have been sent is never changed: a later edit is its own
// entry, so the key of a send always stands for the same words.
//
// The queue and a copy of the last list live in their own IndexedDB database.
// The copy is wiped when the item index is (a session that ended); the queue
// only when the person signs out on purpose, like the capture queue.

import { ApiFailure, getJson, postJson } from './api';
import { flag, markHook } from './markHook';
import type { Anchor, Style } from './markPlace';

export type { Style } from './markPlace';

export interface Mark {
  /** `MK-n`, or `local-…` while the server has not made it. */
  id: string;
  /** What the screens know it by: the id it had when it was first made here, so a mark does not change under the person's hands when the server numbers it. */
  ref?: string;
  /** What an update sends back as `expected_version`; null for a mark not read from the server yet. */
  v: string | null;
  target: string;
  style: Style;
  quote: string | null;
  before: string | null;
  after: string | null;
  section: string | null;
  note: string | null;
  created_ms: number;
  updated_ms: number;
}

/** The fields of a mark that are written. */
type Fields = Pick<Mark, 'target' | 'style' | 'quote' | 'before' | 'after' | 'section' | 'note'>;
type Change = Partial<Omit<Fields, 'target'>>;
type Unset = 'quote' | 'before' | 'after' | 'section' | 'note';

export interface Entry {
  /** Order of arrival (ms, strictly rising): also the IndexedDB key. */
  n: number;
  key: string;
  op: 'create' | 'update' | 'void';
  /** The mark: its server id, or the local id of a mark still to be created. */
  id: string;
  /** A create: every field. */
  fields?: Fields;
  /** An update: what is set, and what is taken away. */
  set?: Change;
  unset?: Unset[];
  /** An update of a note: the note this person was looking at. */
  was?: string | null;
  state: 'waiting' | 'refused' | 'conflict';
  why: string | null;
  /** A conflict: the note as it is on the server now. */
  theirs?: string | null;
  /** A delete is held back until then, so Undo can still take it away. */
  after?: number;
  /** A note not written yet: kept here, not sent. */
  held?: boolean;
  /** It may have reached the server. */
  tried?: boolean;
  tries?: number;
}

/** A mark with a place on the page, as the notes list it. */
export interface Card {
  m: Mark;
  /** The number of its note on the page. */
  n: number | null;
}

/** A mark whose words cannot be found on the page: `gone`, or on it `many` times with no clear one. */
export interface Lost {
  m: Mark;
  why: 'gone' | 'many';
}

export type Trouble = 'offline' | 'server' | 'signed_out' | null;

export const marks = $state({
  /** `off`: the server has no marks route, so nothing about marks is shown. */
  state: 'unknown' as 'unknown' | 'ready' | 'off',
  /** What the server holds (newest first). */
  server: [] as Mark[],
  /** The server cut the list: a page is read on its own as well. */
  truncated: false,
  entries: [] as Entry[],
  loaded: false,
  /** False when IndexedDB is not usable: the queue then lives for this page only. */
  durable: true,
  sending: false,
  trouble: null as Trouble,
  /** The last read of the list did not get an answer. */
  unread: false,
  /** Notes being typed that are not in the queue yet. */
  typing: 0,
  /** A mark just removed, for Undo. */
  undo: null as { id: string; fields: Fields; until: number } | null,
});

export const UNDO_MS = 6000;
const RETRY_MS = 20_000;
const SOON_MS = 250;
/** A call that gets no answer in this time is treated like a dead connection: the queue must never hang. */
const WAIT_MS = 20_000;

const send = <T>(body: unknown) => postJson<T>('/command', body, AbortSignal.timeout(WAIT_MS));

/** The server's id of each mark made on this device, by the local id it had. */
const refs: Record<string, string> = {};

export const refOf = (m: Mark) => m.ref ?? m.id;

const isNoteStyle = (s: Style) => s === 'note' || s === 'page_note';
const isLocal = (id: string) => id.startsWith('local-');

// ---- what is shown: the server's list with the unsent changes over it ----

/** Every mark, newest first, as the person should see it now. */
export function all(): Mark[] {
  // a plain Map on purpose: it is built fresh here and nothing watches it
  // eslint-disable-next-line svelte/prefer-svelte-reactivity
  const by = new Map<string, Mark>();
  for (const m of marks.server) by.set(m.id, { ...m, ref: refs[m.id] ?? m.id });
  for (const e of marks.entries) {
    if (e.op === 'create' && e.fields) {
      by.set(e.id, { id: e.id, ref: e.id, v: null, created_ms: e.n, updated_ms: e.n, ...e.fields });
    } else if (e.op === 'update') {
      const m = by.get(e.id);
      if (!m) continue;
      Object.assign(m, e.set);
      for (const k of e.unset ?? []) m[k] = null;
    } else by.delete(e.id);
  }
  return [...by.values()].sort((a, b) => b.created_ms - a.created_ms);
}

export const onTarget = (list: Mark[], target: string) => list.filter((m) => m.target === target);

/** The entries that are about a mark and have not reached the server. */
export const unsent = (id: string) => marks.entries.filter((e) => e.id === id);

/** The one note on the whole page (the newest, if two devices each made one). */
export const pageNoteOf = (list: Mark[], target: string) => list.find((m) => m.target === target && m.style === 'page_note');

export const starsOf = (list: Mark[], target: string) => list.filter((m) => m.target === target && m.style === 'star');

/** The pages with a star, newest first, each once. */
export function favourites(list: Mark[]): string[] {
  const out: string[] = [];
  for (const m of list) if (m.style === 'star' && !out.includes(m.target)) out.push(m.target);
  return out;
}

/** The line that tells the truth about saving. */
export function saveLine(): { text: 'Saved' | 'Saving' | 'Waiting for the connection' | 'Not saved'; retry: boolean } {
  if (marks.trouble === 'signed_out' || marks.entries.some((e) => e.state !== 'waiting')) return { text: 'Not saved', retry: true };
  if (marks.trouble === 'offline' || marks.trouble === 'server' || marks.unread) return { text: 'Waiting for the connection', retry: false };
  if (marks.sending || marks.typing > 0 || marks.entries.some((e) => !e.held)) return { text: 'Saving', retry: false };
  return { text: 'Saved', retry: false };
}

// ---- IndexedDB (best effort) ----

const DB = 'flynn-marks';
const QUEUE = 'queue';
const COPY = 'copy';

let dbp: Promise<IDBDatabase | null> | null = null;

function db(): Promise<IDBDatabase | null> {
  dbp ??= new Promise((resolve) => {
    if (typeof indexedDB === 'undefined') return resolve(null);
    try {
      const open = indexedDB.open(DB, 1);
      open.onupgradeneeded = () => {
        open.result.createObjectStore(QUEUE, { keyPath: 'n' });
        open.result.createObjectStore(COPY);
      };
      open.onsuccess = () => resolve(open.result);
      open.onerror = () => resolve(null);
      open.onblocked = () => resolve(null);
    } catch {
      resolve(null);
    }
  });
  return dbp;
}

function done(tx: IDBTransaction): Promise<boolean> {
  return new Promise((resolve) => {
    tx.oncomplete = () => resolve(true);
    tx.onerror = () => resolve(false);
    tx.onabort = () => resolve(false);
  });
}

// writes run one after another, so a put then a delete of one entry land in order
let chain: Promise<void> = Promise.resolve();

function store(name: string, work: (s: IDBObjectStore) => void): Promise<void> {
  const p = chain.then(async () => {
    const d = await db();
    if (!d) {
      marks.durable = false;
      return;
    }
    try {
      const tx = d.transaction(name, 'readwrite');
      work(tx.objectStore(name));
      if (!(await done(tx))) marks.durable = false;
    } catch {
      marks.durable = false;
    }
  });
  chain = p.catch(() => undefined);
  return p;
}

const plain = (e: Entry): Entry => JSON.parse(JSON.stringify($state.snapshot(e))) as Entry;

function save(e: Entry): Promise<void> {
  flag('q', true);
  return store(QUEUE, (s) => void (e.held ? s.delete(e.n) : s.put(plain(e))));
}

function forget(n: number): Promise<void> {
  return store(QUEUE, (s) => void s.delete(n));
}

let opening: Promise<void> | null = null;

/** Read the queue and the copy of the list from this device (once). */
function openStore(): Promise<void> {
  opening ??= (async () => {
    const d = await db();
    if (!d) {
      marks.durable = false;
      marks.loaded = true;
      return;
    }
    try {
      const tx = d.transaction([QUEUE, COPY], 'readonly');
      const q = tx.objectStore(QUEUE).getAll();
      const c = tx.objectStore(COPY).get('all');
      if (await done(tx)) {
        for (const e of q.result as Entry[]) {
          if (marks.entries.some((i) => i.n === e.n) || typeof e.key !== 'string' || !e.id) continue;
          marks.entries.push({ ...e, state: e.state ?? 'waiting', why: e.why ?? null, held: false });
        }
        marks.entries.sort((a, b) => a.n - b.n);
        const copy = c.result as { marks: Mark[]; truncated: boolean } | undefined;
        if (copy && Array.isArray(copy.marks) && marks.state === 'unknown') {
          marks.server = copy.marks;
          marks.truncated = copy.truncated === true;
          marks.state = 'ready';
        }
      } else marks.durable = false;
    } catch {
      marks.durable = false;
    }
    marks.loaded = true;
    if (marks.entries.length === 0) flag('q', false);
  })();
  return opening;
}

// ---- reading the list ----

let reading: Promise<void> | null = null;
let readAgain = false;
let lastTarget: string | undefined;
let soon: ReturnType<typeof setTimeout> | undefined;

interface ListAnswer {
  marks: Mark[];
  truncated?: boolean;
}

async function read(target?: string) {
  try {
    const first = await getJson<ListAnswer>('/marks', AbortSignal.timeout(WAIT_MS));
    let list = first.marks;
    // a list the server cut: the open page is read on its own as well
    if (first.truncated && target) {
      const mine = await getJson<ListAnswer>(`/marks?target=${encodeURIComponent(target)}`, AbortSignal.timeout(WAIT_MS));
      list = [...list.filter((m) => m.target !== target), ...mine.marks].sort((a, b) => b.created_ms - a.created_ms);
    }
    marks.server = list;
    marks.truncated = first.truncated === true;
    marks.state = 'ready';
    marks.unread = false;
    flag('c', true);
    void store(COPY, (s) => void s.put({ marks: $state.snapshot(marks.server), truncated: marks.truncated }, 'all'));
  } catch (e) {
    if (e instanceof ApiFailure && e.status === 404) {
      // the server has no marks yet: nothing about them is shown
      marks.state = 'off';
      marks.server = [];
      void store(COPY, (s) => void s.clear());
      flag('c', false);
      return;
    }
    if (e instanceof ApiFailure && e.status === 401) marks.trouble = 'signed_out';
    else marks.unread = true;
  }
}

/** Read the list from the server (one read at a time; a call during one owes one more). */
export function refresh(target?: string): Promise<void> {
  if (target !== undefined) lastTarget = target;
  if (reading) {
    readAgain = true;
    return reading;
  }
  reading = (async () => {
    try {
      await openStore();
      do {
        readAgain = false;
        await read(lastTarget);
      } while (readAgain);
    } finally {
      reading = null;
    }
  })();
  return reading;
}

/** Another device changed something: read the list again in a moment. */
function changedElsewhere() {
  clearTimeout(soon);
  soon = setTimeout(() => void refresh(), SOON_MS);
}

// ---- sending ----

let timer: ReturnType<typeof setTimeout> | undefined;
let running: Promise<void> | null = null;
let again = false;
let stopped = false;
let started = false;
let inflight: Entry | null = null;

function retryLater(ms = RETRY_MS) {
  if (stopped) return;
  clearTimeout(timer);
  timer = setTimeout(() => void flush(), ms);
}

const gone = (e: Entry) => !marks.entries.some((i) => i.n === e.n);

async function drop(e: Entry) {
  const at = marks.entries.findIndex((i) => i.n === e.n);
  if (at >= 0) marks.entries.splice(at, 1);
  await forget(e.n);
  if (marks.entries.length === 0) flag('q', false);
}

/** The mark's version as the server last said it (null until it is read). */
async function versionOf(id: string): Promise<Mark | null | undefined> {
  let m = marks.server.find((x) => x.id === id);
  if (m && m.v === null) {
    await refresh();
    m = marks.server.find((x) => x.id === id);
  }
  return m;
}

function classify(e: Entry, err: unknown): 'stop' | 'conflict' | 'next' {
  if (err instanceof ApiFailure) {
    if (err.status === 401) {
      marks.trouble = 'signed_out';
      return 'stop';
    }
    if (err.status >= 500 || err.status === 408 || err.status === 429) {
      marks.trouble = 'server';
      return 'stop';
    }
    if ((err.status === 409 || err.status === 412) && e.op !== 'create') return 'conflict';
    e.state = 'refused';
    e.why = err.detail || `The server refused it (${err.code}).`;
    return 'next';
  }
  marks.trouble = 'offline';
  return 'stop';
}

/** The server's mark changed under an entry: read again, then decide. Returns true when the entry is settled. */
async function conflicted(e: Entry): Promise<boolean> {
  await refresh();
  const m = marks.server.find((x) => x.id === e.id);
  if (!m) {
    // gone on the other device: nothing to change or delete
    await drop(e);
    return true;
  }
  if (e.op === 'update') {
    const set = e.set ?? {};
    const same = (Object.keys(set) as (keyof Change)[]).every((k) => (m[k] ?? null) === (set[k] ?? null)) && (e.unset ?? []).every((k) => m[k] === null);
    if (same) {
      await drop(e);
      return true;
    }
    const was = (e.was ?? '') as string;
    if ('note' in set && (m.note ?? '') !== was && (m.note ?? '') !== (set.note ?? '')) {
      // both devices changed the note: keep his words, show the other, let him choose
      e.state = 'conflict';
      e.theirs = m.note;
      e.why = 'This note was changed on another device.';
      await save(e);
      return true;
    }
  }
  e.tries = (e.tries ?? 0) + 1;
  if (e.tries > 2) {
    e.state = 'refused';
    e.why = 'It was changed on another device.';
    await save(e);
    return true;
  }
  return false;
}

/** Send one entry. Returns false if the pass must stop. */
async function sendOne(e: Entry): Promise<boolean> {
  inflight = e;
  e.tried = true;
  try {
    if (e.op === 'create') {
      const r = await send<{ created?: string[] }>({
        v: 1,
        mode: 'apply',
        ops: [{ op: 'create', kind: 'mark', fields: clean(e.fields!) }],
        idempotency_key: e.key,
      });
      const id = r.created?.[0];
      if (!id) throw new ApiFailure(502, 'no_id');
      // the mark is on the server now: the list answers for it, and later entries name it by its id
      const fields = e.fields!;
      refs[id] = e.id;
      marks.server.unshift({ id, v: null, created_ms: e.n, updated_ms: e.n, ...fields });
      for (const o of marks.entries) if (o.id === e.id && o.n !== e.n) o.id = id;
      if (marks.undo?.id === e.id) marks.undo.id = id;
      await drop(e);
      for (const o of marks.entries) if (o.id === id) await save(o);
      return true;
    }
    const m = await versionOf(e.id);
    if (!m) {
      // not on the server (gone from another device): nothing to do
      await drop(e);
      return true;
    }
    if (m.v === null) {
      marks.trouble = 'server';
      return false;
    }
    if (e.op === 'update') {
      const op: Record<string, unknown> = { op: 'update', id: e.id, expected_version: m.v };
      if (e.set && Object.keys(e.set).length > 0) op.set = e.set;
      if (e.unset && e.unset.length > 0) op.unset = e.unset;
      await send({ v: 1, mode: 'apply', ops: [op], idempotency_key: e.key });
      Object.assign(m, e.set);
      for (const k of e.unset ?? []) m[k] = null;
    } else {
      const p = await send<{ plan_id?: string }>({
        v: 1,
        mode: 'plan',
        ops: [{ op: 'void', id: e.id, expected_version: m.v, reason: 'deleted' }],
        idempotency_key: `${e.key}-plan`,
      });
      if (!p.plan_id) throw new ApiFailure(502, 'no_plan');
      await send({ v: 1, mode: 'apply', plan_id: p.plan_id, idempotency_key: `${e.key}-apply` });
      const at = marks.server.findIndex((x) => x.id === e.id);
      if (at >= 0) marks.server.splice(at, 1);
    }
    m.v = null;
    await drop(e);
    return true;
  } catch (err) {
    if (gone(e)) return true;
    const how = classify(e, err);
    if (how === 'conflict') {
      await conflicted(e);
      return true;
    }
    if (how === 'next') await save(e);
    return how === 'next';
  } finally {
    inflight = null;
  }
}

/** The fields of a create as the server takes them: no empty ones. */
function clean(f: Fields): Record<string, unknown> {
  const out: Record<string, unknown> = { target: f.target, style: f.style };
  for (const k of ['quote', 'before', 'after', 'section', 'note'] as const) {
    const v = f[k];
    if (typeof v === 'string' && v.trim() !== '') out[k] = v;
  }
  return out;
}

/** An entry may go now: not held, its time has come, and its mark exists on the server. */
function ready(e: Entry): boolean {
  if (e.state !== 'waiting' || e.held) return false;
  if (e.after !== undefined && e.after > Date.now()) return false;
  // a change to a mark that is still to be made waits for its create
  return !(isLocal(e.id) && e.op !== 'create');
}

async function pass() {
  await openStore();
  marks.trouble = null;
  let sent = 0;
  for (;;) {
    const e = marks.entries.find(ready);
    if (!e) break;
    const before = marks.entries.length;
    if (!(await sendOne(e))) break;
    if (marks.entries.length < before) sent += 1;
  }
  if (sent > 0) await refresh();
  if (marks.trouble === 'offline' || marks.trouble === 'server') retryLater();
  else {
    // a delete held back for Undo is sent when its time comes
    const next = marks.entries.filter((e) => e.state === 'waiting' && !e.held && e.after !== undefined && e.after > Date.now()).map((e) => e.after!);
    if (next.length > 0) retryLater(Math.max(50, Math.min(...next) - Date.now() + 20));
  }
}

/** Send what is waiting. One pass at a time; a call during a pass owes one more. */
export function flush(): Promise<void> {
  if (stopped) return Promise.resolve();
  if (running) {
    again = true;
    return running;
  }
  clearTimeout(timer);
  marks.sending = true;
  running = (async () => {
    try {
      do {
        again = false;
        await pass();
      } while (again);
    } finally {
      marks.sending = false;
      running = null;
    }
  })();
  return running;
}

/** Keep marks going: read what this device kept, send what is waiting, send again when online. Safe to call again. */
export function startMarks(): void {
  stopped = false;
  if (!started) {
    started = true;
    addEventListener('online', () => void flush());
  }
  markHook.ledger = changedElsewhere;
  void openStore().then(() => flush());
}

/** The GEM screen closed: the list is no longer read on a change elsewhere. The queue keeps going. */
export function leaveMarks(): void {
  if (markHook.ledger === changedElsewhere) markHook.ledger = null;
  clearTimeout(soon);
}

// ---- what the screens do ----

let lastN = 0;
function nextN(): number {
  lastN = Math.max(lastN + 1, Date.now());
  return lastN;
}

const newKey = () => `portal-mark-${crypto.randomUUID()}`;

function push(e: Omit<Entry, 'n' | 'key' | 'state' | 'why'>): Entry {
  const entry: Entry = { ...e, n: nextN(), key: newKey(), state: 'waiting', why: null };
  marks.entries.push(entry);
  void save(entry).then(() => flush());
  return entry;
}

/** A new mark. A note with no words yet is kept here, not sent, until it has some. */
export function addMark(target: string, style: Style, anchor: Anchor | null, note = ''): string {
  const id = `local-${crypto.randomUUID()}`;
  const fields: Fields = {
    target,
    style,
    quote: anchor?.quote ?? null,
    before: anchor?.before ?? null,
    after: anchor?.after ?? null,
    section: anchor?.section ?? null,
    note: note.trim() === '' ? null : note,
  };
  push({ op: 'create', id, fields, held: isNoteStyle(style) && note.trim() === '' });
  return id;
}

const find = (id: string) => all().find((m) => m.id === id || m.ref === id);

/**
 * Change a mark. A mark not sent yet takes it in its own entry; one that is
 * waiting for its send takes it too; otherwise it is a change of its own.
 */
function edit(which: string, set: Change, unset: Unset[] = []) {
  const m = find(which);
  if (!m) return;
  const id = m.id;
  const create = marks.entries.find((e) => e.op === 'create' && e.id === id && !e.tried);
  if (create?.fields) {
    Object.assign(create.fields, set);
    for (const k of unset) create.fields[k] = null;
    create.held = isNoteStyle(create.fields.style) && (create.fields.note ?? '').trim() === '';
    void save(create).then(() => flush());
    return;
  }
  const open = marks.entries.find((e) => e.op === 'update' && e.id === id && e !== inflight && !e.tried);
  if (open) {
    open.set = { ...open.set, ...set };
    open.unset = [...new Set([...(open.unset ?? []).filter((k) => !(k in set)), ...unset])];
    for (const k of unset) delete open.set[k];
    open.key = newKey();
    open.state = 'waiting';
    open.why = null;
    void save(open).then(() => flush());
    return;
  }
  push({ op: 'update', id, set, unset: unset.length > 0 ? unset : undefined, was: m.note });
}

export const setStyle = (id: string, style: Style) => edit(id, { style });

export const placeAgain = (id: string, a: Anchor) => edit(id, { quote: a.quote, before: a.before, after: a.after, section: a.section });

/** A note's words. Empty words take the note away; a note on text needs words, so it stays as it was. */
export function setNote(which: string, text: string) {
  const m = find(which);
  if (!m) return;
  if (text.trim() === '') {
    if (m.style === 'page_note') removeMark(m.id, false);
    else if (!isNoteStyle(m.style) && m.note) edit(m.id, {}, ['note']);
    return;
  }
  if (text === m.note) return;
  edit(m.id, { note: text });
}

/** Take a mark away. A mark never sent just goes. Otherwise it is deleted in a moment, so Undo can stop it. */
export function removeMark(which: string, undoable = true) {
  const m = find(which);
  if (!m) return;
  const id = m.id;
  const create = marks.entries.find((e) => e.op === 'create' && e.id === id && !e.tried);
  for (const e of marks.entries.filter((x) => x.id === id && x !== create && !x.tried)) void drop(e);
  if (create) {
    void drop(create);
  } else {
    push({ op: 'void', id, after: Date.now() + (undoable ? UNDO_MS : 0) });
  }
  if (undoable && m.style !== 'star') {
    const { target, style, quote, before, after, section, note } = m;
    marks.undo = { id, fields: { target, style, quote, before, after, section, note }, until: Date.now() + UNDO_MS };
  }
}

/** Take Remove back: the delete is stopped, or, when it already went, the mark is made again. */
export function undoRemove() {
  const u = marks.undo;
  if (!u) return;
  marks.undo = null;
  const e = marks.entries.find((x) => x.op === 'void' && x.id === u.id && !x.tried);
  if (e) {
    void drop(e);
    return;
  }
  const f = u.fields;
  addMark(f.target, f.style, f.quote ? { quote: f.quote, before: f.before ?? '', after: f.after ?? '', section: f.section ?? '' } : null, f.note ?? '');
}

/** The star of a page: on makes one if there is none; off takes away every one (two devices may each have made one). */
export function setStar(target: string, on: boolean) {
  const have = starsOf(all(), target);
  if (on && have.length === 0) addMark(target, 'star', null);
  else if (!on) for (const m of have) removeMark(m.id, false);
}

/** The words of the note on a whole page. */
export function setPageNote(target: string, text: string) {
  const m = pageNoteOf(all(), target);
  if (m) setNote(m.id, text);
  else if (text.trim() !== '') addMark(target, 'page_note', null, text);
}

/** A conflict: keep his words (sent on the new version of the mark) or take the other. */
export function resolve(n: number, keep: 'mine' | 'theirs') {
  const e = marks.entries.find((x) => x.n === n);
  if (!e) return;
  if (keep === 'theirs') {
    void drop(e);
    return;
  }
  e.state = 'waiting';
  e.why = null;
  e.theirs = undefined;
  e.was = null;
  e.tries = 0;
  e.key = newKey();
  void save(e).then(() => flush());
}

/** Throw away an entry that was refused. */
export function discard(n: number) {
  const e = marks.entries.find((x) => x.n === n);
  if (!e) return;
  // what hangs on a mark that was never made goes with it
  for (const o of marks.entries.filter((x) => x.id === e.id && x.n !== n)) void drop(o);
  void drop(e);
}

/** "Try again": refused entries go out again, and the list is read again. */
export function retry() {
  for (const e of marks.entries) {
    if (e.state === 'refused') {
      e.state = 'waiting';
      e.why = null;
      void save(e);
    }
  }
  marks.trouble = null;
  void flush();
  void refresh();
}

/** The marks this device keeps are wiped: the copy of the list, and the unsent changes when the person signs out on purpose. */
export async function clearMarkCopy(): Promise<void> {
  marks.server = [];
  marks.state = 'unknown';
  await store(COPY, (s) => void s.clear());
  flag('c', false);
}

export async function clearMarks(): Promise<void> {
  stopped = true;
  clearTimeout(timer);
  clearTimeout(soon);
  marks.entries.splice(0, marks.entries.length);
  marks.undo = null;
  marks.trouble = null;
  await store(QUEUE, (s) => void s.clear());
  flag('q', false);
  await clearMarkCopy();
}

/**
 * Words typed into a note are sent a moment after the person stops, or when
 * they leave the field. While some are not sent, the line says "Saving".
 */
export function typer(commit: (text: string) => void, ms = 700) {
  let t: ReturnType<typeof setTimeout> | undefined;
  let waiting: string | null = null;
  const run = () => {
    clearTimeout(t);
    if (waiting === null) return;
    const v = waiting;
    waiting = null;
    marks.typing -= 1;
    commit(v);
  };
  return {
    input(v: string) {
      if (waiting === null) marks.typing += 1;
      waiting = v;
      clearTimeout(t);
      t = setTimeout(run, ms);
    },
    flush: run,
  };
}
