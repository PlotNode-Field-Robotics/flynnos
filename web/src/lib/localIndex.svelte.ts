// The compact item index, kept in the browser (Portal stage 4, FT-265/FT-456).
//
// What it holds: for each item only what GET /api/v1/index sends (id, kind,
// title, status, tags, updated, version). The copy lives in IndexedDB so the
// palette answers with no round trip and keeps answering when the network is
// gone. The server stays the source of truth: the copy is only ever replaced
// from the server's answers, never edited here.
//
// The marker is the server's `epoch` and `head` together. The copy is thrown
// away, not repaired, when:
//   - the server says `reset` (our head is ahead of its: a restored ledger),
//   - the epoch in an answer is not the epoch we hold (the daemon restarted,
//     or the model changed what a row holds, so old rows may hold fields that
//     are now sensitive),
//   - there are rows but no marker (a walk that never finished),
//   - the person signs out (clearIndex).
// A walk writes its marker only when it has seen the last page.
//
// People records (kind `person`) are never kept: the server leaves them out
// and this file drops them again if one ever arrives (RL-53).

import { ApiFailure, getJson } from './api';

export interface IndexItem {
  id: string;
  kind: string;
  title: string;
  status: string | null;
  tags: string[];
  updated: number | null;
  v: string | null;
  /** Category, priority and the parent's id (tickets), when the item has them. */
  category: string | null;
  priority: string | null;
  parent: string | null;
  /**
   * The display labels of the category and, for a second-level one, its area
   * (`Home Assistant`, `FlynnOS`), from the category records (FT-654).
   */
  categoryLabel: string | null;
  areaLabel: string | null;
  /** The server's ticket lane (`needs_flynn` ... `done`); tickets only. */
  lane: string | null;
  /** The ticket waits on Flynn (`waiting_on = owner`). */
  needsYou: boolean;
  /**
   * The ticket's due, start and planned dates as stored (`2026-12-13`, or a
   * day and a time), when the row carries them (FT-674: the list shows due,
   * the Tickets timeline places by due, planned or start).
   */
  due: string | null;
  start: string | null;
  planned: string | null;
  /** The ids of the open tickets that block this one, and how many more the server does not name (FT-691). */
  blockedBy: string[];
  otherBlockers: number;
  /** An asset that is not confirmed yet (FT-2011). */
  unconfirmed: boolean;
  /** Who made it (`flynn`, an agent's name), or null. */
  createdBy: string | null;
  /** Lower-cased copies for matching, built on load; never stored. */
  lc: { id: string; title: string; tags: string[]; kind: string; status: string };
}

interface WireRow {
  id: string;
  gone?: boolean;
  kind?: string;
  title?: string;
  status?: string;
  tags?: string[];
  updated?: number;
  v?: string;
  category?: string;
  priority?: string;
  parent?: string;
  category_label?: string;
  area_label?: string;
  lane?: string;
  needs_you?: boolean;
  due?: string;
  start?: string;
  planned?: string;
  blocked_by?: string[];
  other_blockers?: number;
  unconfirmed?: boolean;
  created_by?: string;
}

interface WirePage {
  epoch: string;
  head: number;
  rows: WireRow[];
  next: string | null;
  reset: boolean;
}

interface Marker {
  epoch: string;
  head: number;
  at: number;
  /** The row format this web build stores ([`FORMAT`]); a copy of another format is listed again. */
  format?: number;
}

/**
 * The format of a stored row. Bump it whenever the page keeps a field it did
 * not keep before: a copy an older build stored lacks it, and the server's
 * epoch alone cannot tell (the daemon may have changed first), so a copy of
 * any other format is dropped and the index listed again once.
 * 2: category, priority and parent (FT-542).
 * 3: category and area labels, lane and needs-you (FT-654).
 * 4: due, start and planned dates (FT-674).
 * 5: what blocks a ticket (FT-691).
 * 6: an asset's unconfirmed flag; no reading rows (FT-2011).
 * 7: who made it (FT-2010).
 */
export const FORMAT = 7;

/** Kinds that never enter the browser copy. */
const NEVER = new Set(['person']);

export const localIndex = $state({
  /** Bumps whenever the rows change, so a search re-runs. */
  version: 0,
  count: 0,
  /** When the last sync finished (ms), or null if never. */
  syncedAt: null as number | null,
  state: 'idle' as 'idle' | 'syncing' | 'ok' | 'offline' | 'unavailable' | 'error',
  /** The answer of navigator.storage.persist(), once asked. */
  persisted: null as boolean | null,
});

// plain Maps on purpose: `localIndex.version` is the reactive signal, so a
// sync of thousands of rows does not make thousands of reactive writes
// eslint-disable-next-line svelte/prefer-svelte-reactivity
let rows = new Map<string, IndexItem>();
let marker: Marker | null = null;
let loaded: Promise<void> | null = null;
let running: Promise<void> | null = null;
/** A sync was asked for while one ran: one more pass is owed. */
let dirty = false;
/**
 * The generation of the copy. clearIndex (sign-out, a 401) bumps it; every
 * step of a walk checks it after each await and before each write, and a walk
 * of an older generation drops what it holds and writes nothing, so a sync in
 * flight at sign-out cannot put rows or a marker back.
 */
let gen = 0;
let ctl: AbortController | null = null;

/** Every item now in the copy. */
export function allItems(): IndexItem[] {
  void localIndex.version;
  return [...rows.values()];
}

/** One wire row as an item of the copy (null for a gone row, a hidden kind or a row with no id or kind). */
export function indexItemOf(r: unknown): IndexItem | null {
  return r && typeof r === 'object' ? build(r as WireRow) : null;
}

function build(r: WireRow): IndexItem | null {
  if (r.gone || !r.id || !r.kind || NEVER.has(r.kind)) return null;
  const title = r.title ?? '';
  const tags = Array.isArray(r.tags) ? r.tags.filter((t) => typeof t === 'string') : [];
  return {
    id: r.id,
    kind: r.kind,
    title,
    status: r.status ?? null,
    tags,
    updated: typeof r.updated === 'number' ? r.updated : null,
    v: r.v ?? null,
    category: typeof r.category === 'string' ? r.category : null,
    priority: typeof r.priority === 'string' ? r.priority : null,
    parent: typeof r.parent === 'string' ? r.parent : null,
    categoryLabel: typeof r.category_label === 'string' ? r.category_label : null,
    areaLabel: typeof r.area_label === 'string' ? r.area_label : null,
    lane: typeof r.lane === 'string' ? r.lane : null,
    needsYou: r.needs_you === true,
    due: dateOf(r.due),
    start: dateOf(r.start),
    planned: dateOf(r.planned),
    blockedBy: Array.isArray(r.blocked_by) ? r.blocked_by.filter((b) => typeof b === 'string') : [],
    otherBlockers: typeof r.other_blockers === 'number' ? r.other_blockers : 0,
    unconfirmed: r.unconfirmed === true,
    createdBy: typeof r.created_by === 'string' && r.created_by !== '' ? r.created_by : null,
    lc: {
      id: r.id.toLowerCase(),
      title: title.toLowerCase(),
      tags: tags.map((t) => t.toLowerCase()),
      kind: r.kind.toLowerCase(),
      status: (r.status ?? '').toLowerCase(),
    },
  };
}

/** A date as the server stores it (`2026-12-13`, maybe with a time after), or null. */
function dateOf(v: unknown): string | null {
  return typeof v === 'string' && /^\d{4}-\d{2}-\d{2}/.test(v) ? v : null;
}

/** What is written to IndexedDB: the wire fields only. */
function stored(i: IndexItem): WireRow {
  const o: WireRow = { id: i.id, kind: i.kind, title: i.title, tags: i.tags };
  if (i.status !== null) o.status = i.status;
  if (i.updated !== null) o.updated = i.updated;
  if (i.v !== null) o.v = i.v;
  if (i.category !== null) o.category = i.category;
  if (i.priority !== null) o.priority = i.priority;
  if (i.parent !== null) o.parent = i.parent;
  if (i.categoryLabel !== null) o.category_label = i.categoryLabel;
  if (i.areaLabel !== null) o.area_label = i.areaLabel;
  if (i.lane !== null) o.lane = i.lane;
  if (i.needsYou) o.needs_you = true;
  if (i.due !== null) o.due = i.due;
  if (i.start !== null) o.start = i.start;
  if (i.planned !== null) o.planned = i.planned;
  if (i.blockedBy.length > 0) o.blocked_by = i.blockedBy;
  if (i.otherBlockers > 0) o.other_blockers = i.otherBlockers;
  if (i.unconfirmed) o.unconfirmed = true;
  if (i.createdBy !== null) o.created_by = i.createdBy;
  return o;
}

// ---- IndexedDB (best effort: with none, the copy lives for this page only) ----

const DB = 'flynn-index';
const ROWS = 'rows';
const META = 'meta';

let dbp: Promise<IDBDatabase | null> | null = null;

function db(): Promise<IDBDatabase | null> {
  dbp ??= new Promise((resolve) => {
    if (typeof indexedDB === 'undefined') return resolve(null);
    try {
      const open = indexedDB.open(DB, 1);
      open.onupgradeneeded = () => {
        open.result.createObjectStore(ROWS, { keyPath: 'id' });
        open.result.createObjectStore(META);
      };
      open.onsuccess = () => {
        // another tab (a newer build) wants to upgrade or delete the
        // database: let go at once so it is not blocked; this page then
        // keeps its copy in memory only
        open.result.onversionchange = () => {
          open.result.close();
          dbp = Promise.resolve(null);
        };
        resolve(open.result);
      };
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

interface Write {
  clear?: boolean;
  put?: WireRow[];
  del?: string[];
  marker?: Marker | null;
}

// writes to IndexedDB run one after another, and each carries the generation
// it was made for: one made for an older generation is dropped when its turn
// comes, so it cannot land after a clear
let chain: Promise<void> = Promise.resolve();

function persist(w: Write, g: number): Promise<void> {
  const p = chain.then(() => (g === gen ? write(w) : undefined));
  chain = p.catch(() => undefined);
  return p;
}

async function write(w: Write): Promise<void> {
  const d = await db();
  if (!d) return;
  try {
    const tx = d.transaction([ROWS, META], 'readwrite');
    const r = tx.objectStore(ROWS);
    const m = tx.objectStore(META);
    if (w.clear) r.clear();
    for (const id of w.del ?? []) r.delete(id);
    for (const row of w.put ?? []) r.put(row);
    if (w.marker === null) m.delete('marker');
    else if (w.marker) m.put(w.marker, 'marker');
    await done(tx);
  } catch {
    // the copy then lives for this page only; the next sync refills it
  }
}

function isMarker(x: unknown): x is Marker {
  return (
    !!x &&
    typeof x === 'object' &&
    typeof (x as Marker).epoch === 'string' &&
    typeof (x as Marker).head === 'number'
  );
}

async function load(): Promise<void> {
  const g = gen;
  const d = await db();
  if (!d) return;
  try {
    const tx = d.transaction([ROWS, META], 'readonly');
    const all = tx.objectStore(ROWS).getAll();
    const m = tx.objectStore(META).get('marker');
    if (!(await done(tx)) || g !== gen) return;
    // a marker from another row format is not ours: the copy is listed again
    marker = isMarker(m.result) && m.result.format === FORMAT ? m.result : null;
    rows = new Map();
    for (const w of all.result as WireRow[]) {
      const i = build(w);
      if (i) rows.set(i.id, i);
    }
    publish();
    // a copy with no marker is a walk that never finished: not trusted
    if (!marker && rows.size > 0) await wipe(g);
    if (marker) localIndex.syncedAt = marker.at;
  } catch {
    // unreadable: start empty
  }
}

function publish() {
  localIndex.count = rows.size;
  localIndex.version += 1;
}

async function wipe(g: number) {
  rows = new Map();
  marker = null;
  localIndex.syncedAt = null;
  publish();
  await persist({ clear: true, marker: null }, g);
}

/**
 * Drop the copy (sign-out, a 401): memory and IndexedDB. A sync in flight is
 * aborted and, whatever it still holds, writes nothing after this.
 */
export async function clearIndex(): Promise<void> {
  gen += 1;
  ctl?.abort();
  dirty = false;
  loaded ??= Promise.resolve();
  await wipe(gen);
  localIndex.state = 'idle';
}

/** Load the stored copy so a search works before (or without) a network. */
export function openIndex(): Promise<void> {
  return (loaded ??= load());
}

/**
 * Bring the copy up to date: a delta from the marker, or a full listing when
 * there is no marker or the server says the marker is not ours. Safe to call
 * often; a call while one runs shares it.
 */
export function syncIndex(): Promise<void> {
  if (running) {
    // a change that arrives mid-walk may be after the page it was reading:
    // one more pass is owed when this one ends
    dirty = true;
    return running;
  }
  running = (async () => {
    try {
      // bounded: a busy ledger cannot keep this loop going for ever
      for (let pass = 0; pass < 3; pass++) {
        dirty = false;
        await walk();
        if (!dirty) break;
      }
    } finally {
      running = null;
    }
  })();
  return running;
}

/** A walk restarts at most this many times when the server changes under it. */
const MAX_RESTARTS = 2;

async function walk(): Promise<void> {
  const g = gen;
  await openIndex();
  if (g !== gen) return;
  ctl = new AbortController();
  const signal = ctl.signal;
  localIndex.state = 'syncing';
  let since = marker;
  let after: string | null = null;
  let first = true;
  let firstHead = 0;
  let epoch = '';
  let restarts = 0;
  try {
    for (;;) {
      // eslint-disable-next-line svelte/prefer-svelte-reactivity
      const q = new URLSearchParams();
      if (since) {
        q.set('since', String(since.head));
        q.set('epoch', since.epoch);
      }
      if (after) q.set('after', after);
      const page = await getJson<WirePage>(`/index${q.size ? `?${q}` : ''}`, signal);
      if (g !== gen) return;
      if (typeof page.epoch !== 'string' || !Array.isArray(page.rows)) throw new ApiFailure(502, 'bad_index');

      if (first) {
        first = false;
        firstHead = page.head;
        epoch = page.epoch;
        const foreign = marker !== null && marker.epoch !== page.epoch;
        if (page.reset || foreign || !marker) {
          // everything we hold is dropped, and until the last page arrives we
          // hold no marker: an interrupted walk starts over
          await wipe(g);
          if (g !== gen) return;
          since = null;
        }
      } else if (page.epoch !== epoch) {
        // the server changed under the walk: start again from nothing, but
        // only twice; a server that keeps changing is an error, not a loop
        if (++restarts > MAX_RESTARTS) {
          await wipe(g);
          if (g === gen) localIndex.state = 'error';
          return;
        }
        await wipe(g);
        if (g !== gen) return;
        since = null;
        after = null;
        first = true;
        continue;
      }

      const put: WireRow[] = [];
      const del: string[] = [];
      for (const r of page.rows) {
        const item = build(r);
        if (item) {
          rows.set(item.id, item);
          put.push(stored(item));
        } else {
          rows.delete(r.id);
          del.push(r.id);
        }
      }
      after = page.next;
      const last = after === null;
      const next: Marker | undefined = last ? { epoch, head: firstHead, at: Date.now(), format: FORMAT } : undefined;
      await persist({ put, del, marker: next }, g);
      if (g !== gen) return;
      if (next) marker = next;
      publish();
      if (last) break;
    }
    localIndex.syncedAt = marker?.at ?? Date.now();
    localIndex.state = 'ok';
    void askPersist();
  } catch (e) {
    // a walk of an older generation (or an aborted fetch) says nothing
    if (g !== gen) return;
    // a half-done walk keeps no marker, so the next sync starts clean; what
    // is held stays searchable
    if (e instanceof ApiFailure) {
      // 401: the app is signing the person out (and clearing this copy); that
      // is not "offline"
      if (e.status === 401) localIndex.state = 'idle';
      else if (e.status === 501 || e.status === 404) localIndex.state = 'unavailable';
      else localIndex.state = 'error';
    } else localIndex.state = 'offline';
  }
}

async function askPersist() {
  if (localIndex.persisted !== null) return;
  try {
    localIndex.persisted = (await navigator.storage?.persist?.()) ?? false;
  } catch {
    localIndex.persisted = false;
  }
}
