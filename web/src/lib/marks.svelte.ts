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
//   - unreachable, 429 or 401: kept, waiting; the pass stops. It is tried again
//     when the browser is online, after a short wait, or on "Try again". A 401
//     does not clear anything: only the person signing out does, after a
//     warning;
//   - 502, 503, 504: the server or the way to it is down (a restart): the same,
//     and never the entry's fault;
//   - 500 or 408: counted against the entry only when the list can be read
//     right after, so the server is proven to work. An entry that fails three
//     times so is set aside as refused (Try again, Discard) and the pass goes
//     on with the entries that do not depend on it (those about other marks).
//     It gets one new try after a later start or a successful send;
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
// only when the person signs out on purpose, like the capture queue. Two tabs
// share the queue: a pass runs under a Web Lock and reads the queue from the
// disk first, so a change another tab sent, took back (Undo) or wiped is not
// sent from here. A create another tab already sent is not changed here: the
// change becomes one of its own (FT-1781). Words still being typed are also kept as a draft in
// localStorage (lib/markHook.ts), for a page that closes before the disk
// write is done.
//
// There is no owner name on the queue: one person owns each FlynnOS server.

import { ApiFailure, getJson, postJson } from './api';
import { countEntries, markHook, readDrafts, writeDrafts, type Draft } from './markHook';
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
  /** Server errors in a row on this entry. */
  fails?: number;
  /** Set aside because of server errors: it gets one new try after a later start or a successful send. */
  byServer?: boolean;
  /** It is on the disk (set here, not stored): another tab may have taken it away from there. */
  saved?: boolean;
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
/** A change elsewhere is read after at most this long, however many more come. */
const SOON_MAX_MS = 2000;
const FAILS = 3;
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

/** True when the write is on the disk; false when it failed (no storage, no room). */
function store(name: string, work: (s: IDBObjectStore) => void): Promise<boolean> {
  const p = chain.then(async () => {
    const d = await db();
    try {
      if (d) {
        const tx = d.transaction(name, 'readwrite');
        work(tx.objectStore(name));
        if (await done(tx)) return true;
      }
    } catch {
      // as a transaction that failed
    }
    marks.durable = false;
    return false;
  });
  chain = p.then(() => undefined).catch(() => undefined);
  return p;
}

const plain = (e: Entry): Entry => JSON.parse(JSON.stringify($state.snapshot(e))) as Entry;

function save(e: Entry): Promise<void> {
  return store(QUEUE, (s) => void (e.held ? s.delete(e.n) : s.put(plain(e)))).then((ok) => {
    // `saved` says the disk has these words: after a failed write it does not
    if (!e.held) e.saved = ok;
  });
}

/** Entries taken away here whose delete from the disk is not done yet: a read of the disk must not bring them back. */
// plain sets on purpose: nothing draws from them
// eslint-disable-next-line svelte/prefer-svelte-reactivity
const dropping = new Set<number>();

function forget(n: number): Promise<boolean> {
  dropping.add(n);
  return store(QUEUE, (s) => void s.delete(n)).finally(() => dropping.delete(n));
}

// the server id of each create that went out, for another tab that still holds the create
const SENT = 'flynnos.marks.sent';
const SENT_MAX = 20;

function sentIds(): Record<string, string> {
  try {
    return JSON.parse(localStorage.getItem(SENT) ?? '{}') as Record<string, string>;
  } catch {
    return {};
  }
}

function noteSent(local: string, id: string) {
  try {
    localStorage.setItem(SENT, JSON.stringify(Object.fromEntries([...Object.entries(sentIds()), [local, id]].slice(-SENT_MAX))));
  } catch {
    // no room or no storage: the other tab's change is then refused by the server, and kept
  }
}

/**
 * A change to a create this tab believes is unsent. Another tab may have sent
 * it meanwhile, and one key must always stand for the same words: the disk is
 * asked in the same transaction, and if the create has left, this change
 * becomes an update of its own.
 */
async function amend(e: Entry, set: Change, unset: Unset[], was: string | null): Promise<void> {
  let sent: { later: Entry; create?: Entry } | null = null;
  const ok = await store(QUEUE, (s) => {
    const q = s.get(e.n);
    q.onsuccess = () => {
      const create = q.result as Entry | undefined;
      const id = create ? (create.tried ? create.id : undefined) : sentIds()[e.id];
      if (id === undefined) {
        if (e.held) s.delete(e.n);
        else s.put(plain(e));
        return;
      }
      const later: Entry = { n: nextN(), key: newKey(), op: 'update', id, set, unset: unset.length > 0 ? unset : undefined, was, state: 'waiting', why: null };
      s.put(JSON.parse(JSON.stringify(later)));
      sent = { later, create };
    };
  });
  const out = sent as { later: Entry; create?: Entry } | null;
  if (!out) {
    if (!e.held) e.saved = ok;
    return;
  }
  const at = marks.entries.findIndex((i) => i.n === e.n);
  // the create as it was sent, or nothing when it is done with
  if (out.create && at >= 0) marks.entries[at] = { ...out.create, saved: true };
  else if (at >= 0) marks.entries.splice(at, 1);
  marks.entries.push({ ...out.later, saved: ok });
  if (!out.create) {
    refs[out.later.id] = e.id;
    void refresh();
  }
}

/**
 * The last look before an entry leaves: it goes as the disk has it (another
 * tab may have changed it), marked as sent in the same transaction. False when
 * another tab has taken it away. An entry whose words are not known to be on
 * the disk goes as it is here: the disk says nothing about it.
 */
async function claim(e: Entry): Promise<boolean> {
  let there = true;
  const ok = await store(QUEUE, (s) => {
    const q = s.get(e.n);
    q.onsuccess = () => {
      const disk = q.result as Entry | undefined;
      if (e.saved) {
        if (!disk) {
          there = false;
          return;
        }
        Object.assign(e, { key: disk.key, fields: disk.fields, set: disk.set, unset: disk.unset, was: disk.was });
      }
      s.put(plain(e));
    };
  });
  if (there && ok) e.saved = true;
  return there;
}

/** Everything queued writes are done. */
const settled = () => chain.then(() => undefined);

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
          marks.entries.push({ ...e, state: e.state ?? 'waiting', why: e.why ?? null, held: false, saved: true });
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
    strand(false);
    revive();
    marks.loaded = true;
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
    // drafts left by a page that closed are put back once per start, in the next pass
    if (!draftsDone && readDrafts().length > 0) void flush();
    void store(COPY, (s) => void s.put({ marks: $state.snapshot(marks.server), truncated: marks.truncated }, 'all'));
  } catch (e) {
    if (e instanceof ApiFailure && e.status === 404) {
      // the server has no marks yet: nothing about them is shown
      marks.state = 'off';
      marks.server = [];
      void store(COPY, (s) => void s.clear());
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

let soonSince = 0;

/** Another device changed something: read the list again in a moment (never later than SOON_MAX_MS after the first change). */
function changedElsewhere() {
  const now = Date.now();
  if (soonSince === 0) soonSince = now;
  clearTimeout(soon);
  soon = setTimeout(
    () => {
      soonSince = 0;
      void refresh();
    },
    Math.max(0, Math.min(SOON_MS, soonSince + SOON_MAX_MS - now)),
  );
}

// ---- sending ----

let timer: ReturnType<typeof setTimeout> | undefined;
let running: Promise<void> | null = null;
let again = false;
let stopped = false;
let started = false;
let inflight: Entry | null = null;

/** Passes in a row that ended with no way through: the wait before the next grows (20 s, 40 s, 80 s, 160 s). */
let misses = 0;

function retryLater(ms = RETRY_MS * 2 ** Math.min(3, misses)) {
  if (stopped) return;
  clearTimeout(timer);
  timer = setTimeout(() => void flush(), ms);
}

const gone = (e: Entry) => !marks.entries.some((i) => i.n === e.n);

async function drop(e: Entry) {
  const at = marks.entries.findIndex((i) => i.n === e.n);
  if (at >= 0) marks.entries.splice(at, 1);
  await forget(e.n);
}

/** The mark's version as the server last said it (null until it is read). */
async function versionOf(id: string): Promise<Mark | null | undefined> {
  let m = marks.server.find((x) => x.id === id);
  if (!m || m.v === null) {
    await refresh();
    m = marks.server.find((x) => x.id === id);
  }
  return m;
}

function classify(e: Entry, err: unknown): 'stop' | 'conflict' | 'next' | 'maybe' {
  if (err instanceof ApiFailure) {
    if (err.status === 401) {
      marks.trouble = 'signed_out';
      return 'stop';
    }
    if (err.status === 500 || err.status === 408) {
      // the entry's fault only if the server is otherwise well: sendOne finds out
      marks.trouble = 'server';
      return 'maybe';
    }
    if (err.status >= 500 || err.status === 429) {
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
    // on the disk before it leaves: after a lost answer and a reload it is still known as sent (FT-1525)
    if (!(await claim(e))) {
      await drop(e);
      return true;
    }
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
      const deps = marks.entries.filter((o) => o.id === e.id && o.n !== e.n);
      for (const o of deps) o.id = id;
      if (marks.undo?.id === e.id) marks.undo.id = id;
      rekeyDrafts(e.id, id);
      const at = marks.entries.findIndex((i) => i.n === e.n);
      if (at >= 0) marks.entries.splice(at, 1);
      // one transaction: the entries that hang on the new mark are stored under its id and the create goes, so a crash cannot leave them with a local id and no create
      dropping.add(e.n);
      noteSent(e.id, id);
      const moved = await store(QUEUE, (st) => {
        // changes another tab hung on this create are on the disk only: they get the id too
        const q = st.getAll();
        q.onsuccess = () => {
          for (const o of q.result as Entry[]) if (o.id === e.id && o.n !== e.n) st.put({ ...o, id });
          for (const o of deps) {
            if (o.held) st.delete(o.n);
            else st.put(plain(o));
          }
          st.delete(e.n);
        };
      }).finally(() => dropping.delete(e.n));
      // the disk still has the old id for these: what is here is what counts
      if (!moved) for (const o of deps) o.saved = false;
      return true;
    }
    const m = await versionOf(e.id);
    // a list that could not be read (or a session that ended) proves nothing about a mark it lacks
    if (!m && (marks.unread || marks.trouble === 'signed_out')) {
      if (marks.unread) marks.trouble = 'server';
      return false;
    }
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
      await voidIt(e, m.v);
      const at = marks.server.findIndex((x) => x.id === e.id);
      if (at >= 0) marks.server.splice(at, 1);
    }
    m.v = null;
    await drop(e);
    return true;
  } catch (err) {
    if (gone(e)) return true;
    let how = classify(e, err);
    if (how === 'maybe') {
      // the same entry failing again and again must not hold up the rest for ever, but only when the server proves well: the list reads right after
      await refresh();
      if (marks.unread || marks.state === 'off') return false;
      e.fails = (e.fails ?? 0) + 1;
      if (e.fails < FAILS) return false;
      e.state = 'refused';
      e.why = 'The server could not take this change. Try again, or discard it.';
      e.byServer = true;
      marks.trouble = null;
      how = 'next';
    }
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

/**
 * Delete is a plan and then an apply. The server keeps a plan in memory for a
 * while only: a plan that expired, or that a restart lost, is made again (new
 * keys, since the old plan's answer would only be repeated).
 */
async function voidIt(e: Entry, version: string) {
  for (let k = 0; ; k++) {
    const tag = k === 0 ? '' : `-${k}`;
    const p = await send<{ plan_id?: string }>({
      v: 1,
      mode: 'plan',
      ops: [{ op: 'void', id: e.id, expected_version: version, reason: 'deleted' }],
      idempotency_key: `${e.key}-plan${tag}`,
    });
    if (!p.plan_id) throw new ApiFailure(502, 'no_plan');
    try {
      await send({ v: 1, mode: 'apply', plan_id: p.plan_id, idempotency_key: `${e.key}-apply${tag}` });
      return;
    } catch (err) {
      const lost = err instanceof ApiFailure && (err.code === 'plan_not_found' || err.code === 'plan_expired');
      if (!lost || k >= 2) throw err;
    }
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
  if (isLocal(e.id) && e.op !== 'create') return false;
  // and an earlier change to the same mark that is set aside holds the later ones back; other marks go on
  return !marks.entries.some((o) => o.id === e.id && o.n < e.n && o.state !== 'waiting');
}

/** A change to a mark that was never made (its create is not in the queue): it can only be seen and discarded. */
export const stranded = (e: Entry) => isLocal(e.id) && e.op !== 'create' && !marks.entries.some((x) => x.op === 'create' && x.id === e.id);

/** Entries set aside for server errors get one more try (a single failure sets them aside again). */
function revive() {
  for (const e of marks.entries) {
    if (e.state !== 'refused' || !e.byServer) continue;
    e.state = 'waiting';
    e.why = null;
    e.fails = FAILS - 1;
    e.byServer = false;
    void save(e);
  }
}

function strand(write: boolean) {
  for (const e of marks.entries) {
    if (e.state !== 'waiting' || !stranded(e)) continue;
    e.state = 'refused';
    e.why = 'This belongs to a mark that was never saved on this device.';
    if (write) void save(e);
  }
}

/** Run one pass at a time across tabs, where the browser has locks. */
function withLock(work: () => Promise<void>): Promise<void> {
  const locks = typeof navigator === 'undefined' ? undefined : navigator.locks;
  if (!locks?.request) return work();
  return locks.request('flynnos-marks-queue', work) as Promise<void>;
}

/**
 * The queue as the disk has it, inside the lock: what another tab sent, took
 * back (Undo) or wiped is not here any more, and what it made is.
 */
async function reloadQueue() {
  if (!marks.durable) return;
  await settled();
  const d = await db();
  if (!d) return;
  let disk: Entry[];
  try {
    const tx = d.transaction(QUEUE, 'readonly');
    const q = tx.objectStore(QUEUE).getAll();
    if (!(await done(tx))) return;
    disk = q.result as Entry[];
  } catch {
    return;
  }
  const have = new Set(disk.map((e) => e.n));
  let changed = false;
  for (const e of [...marks.entries]) {
    if (!e.saved || e.held || e === inflight || have.has(e.n)) continue;
    marks.entries.splice(marks.entries.indexOf(e), 1);
    changed = true;
  }
  for (const e of disk) {
    if (dropping.has(e.n) || typeof e.key !== 'string' || !e.id) continue;
    const mine = marks.entries.find((i) => i.n === e.n);
    if (mine) {
      // another tab sent the create this change hangs on, and gave it the server's id
      if (isLocal(mine.id) && !isLocal(e.id)) {
        mine.id = e.id;
        changed = true;
      }
      continue;
    }
    marks.entries.push({ ...e, state: e.state ?? 'waiting', why: e.why ?? null, held: false, saved: true });
    changed = true;
  }
  marks.entries.sort((a, b) => a.n - b.n);
  if (changed) void refresh();
}

async function pass() {
  await openStore();
  await withLock(async () => {
    await reloadQueue();
    if (!draftsDone && marks.state === 'ready' && !marks.unread) {
      draftsDone = true;
      await restoreDrafts();
    }
    strand(true);
    marks.trouble = null;
    let sent = 0;
    for (;;) {
      const e = marks.entries.find(ready);
      if (!e) break;
      const before = marks.entries.length;
      if (!(await sendOne(e))) break;
      if (marks.entries.length < before) {
        sent += 1;
        revive();
      }
    }
    if (sent > 0) await refresh();
    if (marks.trouble === 'offline' || marks.trouble === 'server') {
      misses = sent > 0 ? 0 : misses + 1;
      retryLater();
    } else {
      misses = 0;
      // a delete held back for Undo is sent when its time comes
      const next = marks.entries.filter((e) => e.state === 'waiting' && !e.held && e.after !== undefined && e.after > Date.now()).map((e) => e.after!);
      if (next.length > 0) retryLater(Math.max(50, Math.min(...next) - Date.now() + 20));
    }
  });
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

/** Send what this device kept and send again when online, with no GEM screen open (it does not read the change stream). */
export function startSending(): void {
  stopped = false;
  if (!started) {
    started = true;
    addEventListener('online', () => void flush());
    // a page that is going away: words being typed go into the queue now
    addEventListener('pagehide', flushTypers);
    document.addEventListener('visibilitychange', () => {
      if (document.visibilityState === 'hidden') flushTypers();
    });
  }
  void openStore().then(() => flush());
}

/** The GEM screen opened: as above, and the list is read again when another device changes something. */
export function startMarks(): void {
  startSending();
  markHook.ledger = changedElsewhere;
}

/** The GEM screen closed: the list is no longer read on a change elsewhere. The queue keeps going. */
export function leaveMarks(): void {
  if (markHook.ledger === changedElsewhere) markHook.ledger = null;
  clearTimeout(soon);
  soonSince = 0;
}

// ---- what the screens do ----

// the order of arrival, and the key on the disk: the time, with a random part
// so two tabs that save in the same millisecond do not write over each other
let lastN = 0;
function nextN(): number {
  lastN = Math.max(lastN + 0.001, Date.now() + Math.random());
  return lastN;
}

const newKey = () => `portal-mark-${crypto.randomUUID()}`;

function push(e: Omit<Entry, 'n' | 'key' | 'state' | 'why'>, key = newKey()): Entry {
  const entry: Entry = { ...e, n: nextN(), key, state: 'waiting', why: null };
  marks.entries.push(entry);
  void save(entry).then(() => flush());
  return entry;
}

/** A new mark. A note with no words yet is kept here, not sent, until it has some. */
export function addMark(target: string, style: Style, anchor: Anchor | null, note = '', key?: string): string {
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
  push({ op: 'create', id, fields, held: isNoteStyle(style) && note.trim() === '' }, key);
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
    void amend(create, set, unset, m.note).then(() => flush());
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
export function setNote(which: string, text: string): Promise<void> {
  const m = find(which);
  if (!m) return Promise.resolve();
  if (text.trim() === '') {
    if (m.style === 'page_note') removeMark(m.id, false);
    else if (!isNoteStyle(m.style) && m.note) edit(m.id, {}, ['note']);
    return settled();
  }
  if (text === m.note) return Promise.resolve();
  edit(m.id, { note: text });
  return settled();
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
export function setPageNote(target: string, text: string): Promise<void> {
  const m = pageNoteOf(all(), target);
  if (m) return setNote(m.id, text);
  if (text.trim() !== '') addMark(target, 'page_note', null, text);
  return settled();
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
      e.fails = 0;
      e.byServer = false;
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
}

export async function clearMarks(): Promise<void> {
  stopped = true;
  clearTimeout(timer);
  clearTimeout(soon);
  marks.entries.splice(0, marks.entries.length);
  marks.undo = null;
  marks.trouble = null;
  await store(QUEUE, (s) => void s.clear());
  writeDrafts([]);
  try {
    localStorage.removeItem(SENT);
  } catch {
    // storage is off: nothing was kept
  }
  await clearMarkCopy();
}

// ---- words being typed ----

/** Who a note box is for, read when the words change: the mark it belongs to may get its server id meanwhile. */
export interface Who {
  /** `page:<target>` or `mark:<ref>`: one draft per box. */
  k: string;
  target: string;
  /** The mark, or null for a page note not made yet. */
  mark: string | null;
}

// eslint-disable-next-line svelte/prefer-svelte-reactivity
const typers = new Set<{ flush: () => void }>();

function flushTypers() {
  for (const t of [...typers]) t.flush();
}

function putDraft(w: Who, text: string) {
  const create = w.mark ? marks.entries.find((e) => e.op === 'create' && e.id === w.mark)?.fields : undefined;
  // what the note was when typing began, and the key of the mark it may make, stay the same until the words are in the queue
  const prev = readDrafts().find((x) => x.k === w.k);
  const d: Draft = {
    k: w.k,
    target: w.target,
    mark: w.mark,
    text,
    was: prev ? prev.was : w.mark ? (find(w.mark)?.note ?? null) : null,
    key: prev?.key ?? newKey(),
    owner: tabId,
    t: Date.now(),
    ...(create ? { create: { style: create.style, quote: create.quote, before: create.before, after: create.after, section: create.section } } : {}),
  };
  writeDrafts([...readDrafts().filter((x) => x.k !== w.k), d]);
}

/** The words are in the queue (on the disk): the draft has done its work. */
function clearDraft(k: string, text: string) {
  if (!marks.durable) return;
  const list = readDrafts();
  if (list.some((d) => d.k === k && d.text === text)) writeDrafts(list.filter((d) => d.k !== k));
}

/** A mark made here got its server id: its draft follows. */
function rekeyDrafts(from: string, to: string) {
  const list = readDrafts();
  if (list.some((d) => d.mark === from)) writeDrafts(list.map((d) => (d.mark === from ? { ...d, mark: to, create: undefined } : d)));
}

/** This page, for telling its own drafts from another page's. */
const tabId = crypto.randomUUID();
let draftsDone = false;

/** Is a note field in some open page typing this draft right now? A lock per open note field says so exactly; with no locks, a draft touched in the last seconds by another page counts. */
async function live(d: Draft): Promise<boolean> {
  const locks = typeof navigator === 'undefined' ? undefined : navigator.locks;
  if (locks?.request) return (await locks.request(`flynnos-mark-draft-${d.k}`, { ifAvailable: true }, (got) => got === null)) as boolean;
  return d.owner === tabId || Date.now() - (d.t ?? 0) < 5000;
}

/** Words typed over a note that is not the one that was there: both are kept and he chooses. */
function restoreNote(m: Mark, d: Draft): Promise<void> {
  const now = m.note ?? '';
  if (d.was !== undefined && now !== (d.was ?? '') && now !== d.text) {
    const e: Entry = {
      n: nextN(),
      key: newKey(),
      op: 'update',
      id: m.id,
      set: { note: d.text },
      was: d.was,
      state: 'conflict',
      theirs: m.note,
      why: 'This note was changed on another device.',
    };
    marks.entries.push(e);
    void save(e);
    return settled();
  }
  return setNote(m.id, d.text);
}

/**
 * Words typed before the page closed, put into the queue (once per start, inside
 * the queue lock, after the queue was read again). A draft some open note field
 * still owns is left alone. A mark a draft makes carries the draft's own key,
 * so the same draft restored twice is one mark.
 */
async function restoreDrafts() {
  for (const d of readDrafts()) {
    if (restoring.has(d.k) || (await live(d))) continue;
    let done: Promise<void> | null = null;
    const made = d.key !== undefined && marks.entries.some((e) => e.key === d.key);
    if (made) done = settled();
    else if (d.k.startsWith('page:')) {
      const m = pageNoteOf(all(), d.target);
      if (m) done = restoreNote(m, d);
      else if (d.text.trim() !== '') {
        addMark(d.target, 'page_note', null, d.text, d.key);
        done = settled();
      }
    } else {
      const m = d.mark ? find(d.mark) : undefined;
      if (m) done = restoreNote(m, d);
      else if (d.create && d.text.trim() !== '') {
        const c = d.create;
        addMark(d.target, c.style as Style, c.quote ? { quote: c.quote, before: c.before ?? '', after: c.after ?? '', section: c.section ?? '' } : null, d.text, d.key);
        done = settled();
      }
    }
    if (!done) {
      writeDrafts(readDrafts().filter((x) => x.k !== d.k));
      continue;
    }
    restoring.add(d.k);
    void done.then(() => {
      restoring.delete(d.k);
      clearDraft(d.k, d.text);
    });
  }
}
// eslint-disable-next-line svelte/prefer-svelte-reactivity
const restoring = new Set<string>();

/**
 * Words typed into a note are sent a moment after the person stops, or when
 * they leave the field, or when the page is hidden or closed. While some are
 * not sent, the line says "Saving". Each keystroke is also kept as a draft in
 * localStorage, which is written at once, until the queue holds the words.
 */
export function typer(commit: (text: string) => void | Promise<void>, who?: () => Who | undefined, ms = 700) {
  let t: ReturnType<typeof setTimeout> | undefined;
  let waiting: string | null = null;
  let last: Who | null = null;
  const run = () => {
    clearTimeout(t);
    if (waiting === null) return;
    const v = waiting;
    waiting = null;
    marks.typing -= 1;
    const w = last;
    void Promise.resolve(commit(v)).then(() => {
      if (w) clearDraft(w.k, v);
      if (waiting === null) let_go();
    });
  };
  const me = { flush: run };
  typers.add(me);
  // while words of this box are not in the queue, other pages (and this one, at its start) know the draft is live
  const locks = typeof navigator === 'undefined' ? undefined : navigator.locks;
  let release: (() => void) | null = null;
  let claim = 0;
  const hold = (k: string) => {
    if (claim !== 0 || !locks?.request) return;
    const mine = (claim = Date.now() + Math.random());
    void locks
      .request(`flynnos-mark-draft-${k}`, () => new Promise<void>((resolve) => (claim === mine ? (release = resolve) : resolve())))
      .catch(() => undefined);
  };
  const let_go = () => {
    claim = 0;
    release?.();
    release = null;
  };
  return {
    input(v: string) {
      if (waiting === null) marks.typing += 1;
      waiting = v;
      last = who?.() ?? null;
      if (last) {
        putDraft(last, v);
        hold(last.k);
      }
      clearTimeout(t);
      t = setTimeout(run, ms);
    },
    flush: run,
    dispose() {
      run();
      typers.delete(me);
      if (waiting === null) let_go();
    },
  };
}

// what the rest of the app may ask without loading this file first
markHook.counts = () => countEntries(marks.entries);
markHook.wipe = (unsent) => void (unsent ? clearMarks() : clearMarkCopy());
