// The small part of marks (FT-716) the rest of the app may know without
// loading the marks code (lib/marks.svelte.ts comes with the GEM screen).
//
// - `markHook.ledger` is set while a GEM page is open: the change stream calls
//   it, and the marks are fetched again.
// - What this device keeps is read from IndexedDB itself (the database
//   `flynn-marks`), never from a flag in localStorage, so the app can send it,
//   count it or wipe it without loading the code when there is nothing to do.
// - Words being typed into a note are also kept in a small localStorage draft,
//   because a page that closes may not get to finish an IndexedDB write
//   (iPhone). The draft goes once the queue holds the words, and at sign-out.
//
// One person owns every FlynnOS server, so the queue and the drafts carry no
// owner name: a different person on the same browser profile is not a case.

export const markHook = {
  ledger: null as (() => void) | null,
  /** Set by the marks code once it is loaded: what it holds in memory, and how it wipes. */
  counts: null as (() => Kept) | null,
  wipe: null as ((unsent: boolean) => void) | null,
};

const DB = 'flynn-marks';
const DRAFT = 'flynnos-mark-draft';

/** What a person has not sent yet. */
export interface Kept {
  marks: number;
  notes: number;
}

/** The part of a queued entry that says what it is about. */
interface Stored {
  id: string;
  fields?: { note?: string | null };
  set?: { note?: string | null };
}

export interface Draft {
  /** `page:<target>` or `mark:<id>`. */
  k: string;
  target: string;
  /** The mark the words belong to, or null for the note of a whole page not made yet. */
  mark: string | null;
  text: string;
  /** The note as it was when typing began: a different note now means the other device changed it meanwhile. Null: there was none. */
  was?: string | null;
  /** The idempotency key of the mark this draft makes, so restoring it twice ends in one mark. */
  key?: string;
  /** The page that last touched the draft and when, for browsers with no Web Locks. */
  owner?: string;
  t?: number;
  /** A note on words that has no mark yet: what is needed to make it. */
  create?: { style: string; quote: string | null; before: string | null; after: string | null; section: string | null };
}

export function readDrafts(): Draft[] {
  try {
    const v = JSON.parse(localStorage.getItem(DRAFT) ?? '[]') as unknown;
    return Array.isArray(v) ? (v as Draft[]).filter((d) => d && typeof d.k === 'string' && typeof d.text === 'string') : [];
  } catch {
    return [];
  }
}

export function writeDrafts(list: Draft[]) {
  try {
    if (list.length === 0) localStorage.removeItem(DRAFT);
    else localStorage.setItem(DRAFT, JSON.stringify(list));
  } catch {
    // the draft is a second copy: the queue still has the words
  }
}

/** Open the marks database only if it exists (never make it). */
function peekDb(): Promise<IDBDatabase | null> {
  return new Promise((resolve) => {
    if (typeof indexedDB === 'undefined') return resolve(null);
    try {
      const open = indexedDB.open(DB);
      open.onupgradeneeded = () => open.transaction?.abort();
      open.onsuccess = () => resolve(open.result);
      open.onerror = () => resolve(null);
      open.onblocked = () => resolve(null);
    } catch {
      resolve(null);
    }
  });
}

/** What the marks database holds: the unsent changes, and whether a copy of the list is kept. */
export async function keptMarks(): Promise<{ queue: Stored[]; copy: boolean }> {
  const d = await peekDb();
  if (!d) return { queue: [], copy: false };
  try {
    if (!d.objectStoreNames.contains('queue') || !d.objectStoreNames.contains('copy')) return { queue: [], copy: false };
    const tx = d.transaction(['queue', 'copy'], 'readonly');
    const q = tx.objectStore('queue').getAll();
    const c = tx.objectStore('copy').count();
    await new Promise<void>((resolve) => {
      tx.oncomplete = () => resolve();
      tx.onerror = () => resolve();
      tx.onabort = () => resolve();
    });
    return { queue: (q.result as Stored[] | undefined) ?? [], copy: (c.result ?? 0) > 0 };
  } catch {
    return { queue: [], copy: false };
  } finally {
    d.close();
  }
}

/** Notes (changes that carry words) and other changes, in a list of entries. */
export function countEntries(list: Stored[]): Kept {
  let notes = 0;
  let marks = 0;
  for (const e of list) {
    if ((e.fields?.note ?? '').trim() !== '' || (e.set?.note ?? '').trim() !== '') notes += 1;
    else marks += 1;
  }
  return { marks, notes };
}

/** How many marks and notes are on this device and not on the server: the queue, and words still being typed. */
export async function keptCounts(): Promise<Kept> {
  const k = await keptMarks();
  const out = countEntries(k.queue);
  const mem = markHook.counts?.();
  if (mem) {
    out.marks = Math.max(out.marks, mem.marks);
    out.notes = Math.max(out.notes, mem.notes);
  }
  const ids = new Set(k.queue.map((e) => e.id));
  for (const d of readDrafts()) if (d.text.trim() !== '' && !(d.mark && ids.has(d.mark))) out.notes += 1;
  return out;
}

/** Signed in: send what a device kept, even when the GEM screen is not open. */
export function sendKeptMarks() {
  if (markHook.counts) return void import('./marks.svelte').then((m) => m.startSending());
  void keptMarks().then((k) => {
    if (k.queue.length > 0 || readDrafts().length > 0) void import('./marks.svelte').then((m) => m.startSending());
  });
}

/**
 * Wipe the marks this device keeps. Signing out on purpose: the unsent changes
 * and the drafts too (as for captures, after the warning). The server ending
 * the session: only the copy, like the item index.
 */
export function wipeMarks(unsent: boolean) {
  if (unsent) writeDrafts([]);
  if (markHook.wipe) return markHook.wipe(unsent);
  void keptMarks().then((k) => {
    if (k.copy || (unsent && k.queue.length > 0)) void import('./marks.svelte').then((m) => void (unsent ? m.clearMarks() : m.clearMarkCopy()));
  });
}
