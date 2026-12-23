// The offline capture queue (Portal stage 4, FT-268).
//
// Only one safe action is queued: a capture (create-only, idempotent), an
// idea ticket or, with `as: 'note'`, a quick note (FT-864). Every
// press on the Capture screen goes in here first and is then sent, so a
// capture is on this device before the network is asked and a reload, a
// crash or a dead connection cannot lose it. Entries are sent one at a time,
// oldest first, each with the idempotency key it was made with.
//
// An answer decides what happens to an entry:
//   - sent, or "already captured" (a 200 with replayed): done, removed;
//   - unreachable, 5xx, 408, 429, or 401: kept, waiting; the pass stops so
//     later captures never overtake it. It is tried again when the browser
//     says it is online, when the person signs in, after a short wait, or on
//     "Send now". A 401 does not clear the queue: only the person signing out
//     does, after a warning (Security);
//   - any other 4xx, a 409 included (key reused with other text, or the write
//     failed: nothing was written): the server will not take it as written. Kept, marked
//     refused, with the reason; the person edits it or discards it. A
//     refused entry never blocks the ones after it.
//
// The queue lives in its own IndexedDB database, never in the index's. With
// no IndexedDB it lives for this page only and the screen says so.
//
// Each tab holds its own copy in memory, so before a send the entry is read
// again from the device, under a lock shared by the tabs: one that another tab
// sent, discarded or cleared (signing out) is dropped, not sent. A send that
// gets no answer is given up after a while and tried again with the same key.

import { ApiFailure, postJson } from './api';
import { keyFor, settle } from './captureKeys.svelte';
import { syncIndex } from './localIndex.svelte';

export interface QueuedCapture {
  /** Order of arrival (ms, strictly rising): also the IndexedDB key. */
  n: number;
  text: string;
  key: string;
  state: 'waiting' | 'refused';
  /** Plain words for a refusal. */
  why: string | null;
  /** `note`: a quick note of Flynn's (FT-864); absent: an idea ticket, as always. */
  as?: 'note';
}

export type Trouble = 'offline' | 'server' | 'signed_out' | null;

export const queue = $state({
  items: [] as QueuedCapture[],
  loaded: false,
  /** False when IndexedDB is not usable: the queue then lives for this page only. */
  durable: true,
  sending: false,
  /** Why the last pass stopped early, or null. */
  trouble: null as Trouble,
});

export type Outcome =
  | { kind: 'sent'; id: string | null; replayed: boolean }
  | { kind: 'queued' }
  | { kind: 'refused'; why: string };

export const waiting = () => queue.items.filter((i) => i.state === 'waiting');
export const refused = () => queue.items.filter((i) => i.state === 'refused');

// ---- IndexedDB (best effort) ----

const DB = 'flynn-capture';
const STORE = 'queue';

let dbp: Promise<IDBDatabase | null> | null = null;

function db(): Promise<IDBDatabase | null> {
  dbp ??= new Promise((resolve) => {
    if (typeof indexedDB === 'undefined') return resolve(null);
    try {
      const open = indexedDB.open(DB, 1);
      open.onupgradeneeded = () => open.result.createObjectStore(STORE, { keyPath: 'n' });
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

function store(work: (s: IDBObjectStore) => void): Promise<void> {
  const p = chain.then(async () => {
    const d = await db();
    if (!d) {
      queue.durable = false;
      return;
    }
    try {
      const tx = d.transaction(STORE, 'readwrite');
      work(tx.objectStore(STORE));
      if (!(await done(tx))) queue.durable = false;
    } catch {
      queue.durable = false;
    }
  });
  chain = p.catch(() => undefined);
  return p;
}

// `as` is stored only for a note; an entry without it (every idea, and anything
// stored before it was kept) is an idea ticket
const asNote = (e: QueuedCapture): { as?: 'note' } => (e.as === 'note' ? { as: 'note' } : {});

const plain = (e: QueuedCapture): QueuedCapture => ({ n: e.n, text: e.text, key: e.key, state: e.state, why: e.why, ...asNote(e) });

let opening: Promise<void> | null = null;

/** Read the queue from this device (once). Safe to call from anywhere, any time. */
export function openQueue(): Promise<void> {
  opening ??= (async () => {
    const d = await db();
    if (!d) {
      queue.durable = false;
      queue.loaded = true;
      return;
    }
    try {
      const tx = d.transaction(STORE, 'readonly');
      const all = tx.objectStore(STORE).getAll();
      if (await done(tx)) {
        const held = all.result as QueuedCapture[];
        for (const e of held) {
          if (queue.items.some((i) => i.n === e.n) || typeof e.text !== 'string' || typeof e.key !== 'string') continue;
          queue.items.push({ n: e.n, text: e.text, key: e.key, state: e.state === 'refused' ? 'refused' : 'waiting', why: e.why ?? null, ...asNote(e) });
        }
        queue.items.sort((a, b) => a.n - b.n);
      } else queue.durable = false;
    } catch {
      queue.durable = false;
    }
    queue.loaded = true;
  })();
  return opening;
}

let lastN = 0;

function nextN(): number {
  lastN = Math.max(lastN + 1, Date.now());
  return lastN;
}

// ---- sending ----

const RETRY_MS = 20_000;
/** A send with no answer by then is given up, so it cannot hold the queue for ever. */
const SEND_TIMEOUT_MS = 30_000;
let timer: ReturnType<typeof setTimeout> | undefined;
let running: Promise<void> | null = null;
let again = false;
/** What the last send of each entry answered, for the screen that pressed. */
// plain Map on purpose: nothing renders from it
// eslint-disable-next-line svelte/prefer-svelte-reactivity
const answers = new Map<number, { id: string | null; replayed: boolean }>();

/** True from sign-out (the stop function of startQueue) until the next start. */
let stopped = false;

function retryLater() {
  if (stopped) return;
  clearTimeout(timer);
  timer = setTimeout(() => void flush(), RETRY_MS);
}

/** Send one entry. Returns false if the pass must stop (it stays waiting). */
async function sendOne(e: QueuedCapture): Promise<boolean> {
  const gone = () => !queue.items.some((i) => i.n === e.n);
  const giveUp = new AbortController();
  const limit = setTimeout(() => giveUp.abort(), SEND_TIMEOUT_MS);
  try {
    const r = await postJson<{ created?: string[]; replayed?: boolean }>(
      '/capture',
      { subject: e.text, idempotency_key: e.key, ...(e.as ? { as: e.as } : {}) },
      giveUp.signal,
    );
    answers.set(e.n, { id: r.created?.[0] ?? null, replayed: r.replayed === true });
    await remove(e.n);
    return true;
  } catch (err) {
    if (gone()) return true;
    if (err instanceof ApiFailure) {
      if (err.status === 401) {
        queue.trouble = 'signed_out';
        return false;
      }
      if (err.status >= 500 || err.status === 408 || err.status === 429) {
        queue.trouble = 'server';
        return false;
      }
      e.state = 'refused';
      e.why = `The server refused it (${err.code}).`;
      await store((s) => void s.put(plain(e)));
      return true;
    }
    queue.trouble = 'offline';
    return false;
  } finally {
    clearTimeout(limit);
  }
}

/** One send at a time across tabs, where the browser has locks. */
function withLock<T>(work: () => Promise<T>): Promise<T> {
  const locks = typeof navigator === 'undefined' ? undefined : navigator.locks;
  if (!locks?.request) return work();
  return locks.request('flynnos-capture-queue', work) as Promise<T>;
}

/** Entry n as the device has it now: null when it is not there any more, undefined when that cannot be told. */
async function onDisk(n: number): Promise<QueuedCapture | null | undefined> {
  await chain; // this tab's own writes first
  if (!queue.durable) return undefined;
  const d = await db();
  if (!d) return undefined;
  try {
    const tx = d.transaction(STORE, 'readonly');
    const got = tx.objectStore(STORE).get(n);
    if (!(await done(tx))) return undefined;
    return (got.result as QueuedCapture | undefined) ?? null;
  } catch {
    return undefined;
  }
}

/** Send one entry, unless another tab has dealt with it. Returns false if the pass must stop. */
function sendIfStillKept(e: QueuedCapture): Promise<boolean> {
  return withLock(async () => {
    const kept = await onDisk(e.n);
    if (kept === null) {
      const at = queue.items.findIndex((i) => i.n === e.n);
      if (at >= 0) queue.items.splice(at, 1);
      return true;
    }
    if (kept?.state === 'refused') {
      e.state = 'refused';
      e.why = kept.why;
      return true;
    }
    return sendOne(e);
  });
}

async function pass() {
  await openQueue();
  queue.trouble = null;
  let sent = 0;
  for (;;) {
    const e = queue.items.find((i) => i.state === 'waiting');
    if (!e) break;
    const before = queue.items.length;
    if (!(await sendIfStillKept(e))) break;
    if (queue.items.length < before) sent += 1;
  }
  if (sent > 0) void syncIndex();
  if (queue.trouble === 'offline' || queue.trouble === 'server') retryLater();
}

/** Send what is waiting, oldest first. One pass at a time; a call during a pass owes one more. */
export function flush(): Promise<void> {
  if (running) {
    again = true;
    return running;
  }
  clearTimeout(timer);
  queue.sending = true;
  running = (async () => {
    try {
      do {
        again = false;
        await pass();
      } while (again);
    } finally {
      queue.sending = false;
      running = null;
    }
  })();
  return running;
}

/**
 * Keep the queue going while the person is signed in: read it, send what is
 * waiting, and send again when the browser comes back online. Returns the
 * function that stops it.
 */
export function startQueue(): () => void {
  const on = () => void flush();
  stopped = false;
  addEventListener('online', on);
  void flush();
  return () => {
    stopped = true;
    removeEventListener('online', on);
    clearTimeout(timer);
  };
}

// ---- what the screens do ----

async function remove(n: number) {
  const at = queue.items.findIndex((i) => i.n === n);
  if (at >= 0) queue.items.splice(at, 1);
  await store((s) => void s.delete(n));
}

/**
 * File a capture: put it on this device, then send. The answer says whether it
 * reached the server, is waiting for it, or was refused (kept to edit).
 */
export async function submit(text: string, as?: 'note'): Promise<Outcome> {
  await openQueue();
  // a note and an idea with the same words are two captures, with two keys
  // (NUL cannot be typed, so no idea's text looks like a note's)
  const keyText = as ? `${as}\u0000${text}` : text;
  const key = keyFor(keyText);
  // the queue owns the key from here on
  settle(keyText);
  const e: QueuedCapture = { n: nextN(), text, key, state: 'waiting', why: null, ...(as ? { as } : {}) };
  queue.items.push(e);
  await store((s) => void s.put(plain(e)));
  await flush();
  const held = queue.items.find((i) => i.n === e.n);
  if (!held) {
    const a = answers.get(e.n);
    answers.delete(e.n);
    return { kind: 'sent', id: a?.id ?? null, replayed: a?.replayed ?? false };
  }
  return held.state === 'refused' ? { kind: 'refused', why: held.why ?? 'The server refused it.' } : { kind: 'queued' };
}

/** Take a kept capture back to change it: it leaves the queue, its text is returned. */
export async function edit(n: number): Promise<string | null> {
  const e = queue.items.find((i) => i.n === n);
  if (!e) return null;
  await remove(n);
  return e.text;
}

/** Throw a kept capture away. */
export function discard(n: number): Promise<void> {
  return remove(n);
}

/** Drop everything (signing out, after the warning). */
export async function clearQueue(): Promise<void> {
  queue.items.splice(0, queue.items.length);
  answers.clear();
  clearTimeout(timer);
  queue.trouble = null;
  await store((s) => void s.clear());
}
