// Clearing a notice (FT-2022): it leaves the list and nothing else happens.
// The ticket is not closed, put off or edited, and every count keeps counting
// it. For a waiting item the server keeps it (a `mark_seen` marker at the
// version shown, so it is the same on every device and a later change shows it
// again). A marker only moves forward, so it is written after the time for an
// Undo, and is kept here until then so that a reload does not lose it. A row
// that is not an item (approval, ARCADE, device) is kept on this device only.

import { confirmed, postJson } from './api';
import { UNDO_MS } from './noticeWrites.svelte';
import { light, reloadLight } from './light.svelte';
import { failText } from './ticketEdit';
import type { Notice } from './notifications.svelte';
import type { CommandEnvelope } from './types';

const KEY = 'flynnos.cleared';

interface Kept {
  /** Rows the server cannot keep: key -> what the row said. */
  here: Record<string, string>;
  /** Items cleared and not yet written: id -> version. */
  pending: Record<string, string>;
  /** The newest comment seen on each of those: id -> number. */
  talk: Record<string, number>;
  /** The release to him each of those showed: id -> claim number. */
  waits: Record<string, number>;
}

function load(): Kept {
  try {
    const o = JSON.parse(localStorage.getItem(KEY) ?? '{}') as Partial<Kept>;
    return { here: o.here ?? {}, pending: o.pending ?? {}, talk: o.talk ?? {}, waits: o.waits ?? {} };
  } catch {
    return { here: {}, pending: {}, talk: {}, waits: {} };
  }
}

export const cleared = $state<Kept & { undo: number; failed: string }>({ ...load(), undo: 0, failed: '' });

/** The last clears, which Undo takes back together. */
let batch: string[] = [];
let timer: ReturnType<typeof setTimeout> | undefined;

function save() {
  try {
    localStorage.setItem(KEY, JSON.stringify({ here: cleared.here, pending: cleared.pending, talk: cleared.talk, waits: cleared.waits }));
  } catch {
    // no storage: the clear lasts as long as the page
  }
}

/** What a row says, as a short mark: a row that says something new shows again. */
function mark(n: Notice): string {
  let h = 0;
  for (const c of `${n.title}\n${n.detail}`) h = (Math.imul(h, 31) + (c.codePointAt(0) ?? 0)) | 0;
  return String(h);
}

export function isCleared(n: Notice): boolean {
  const i = n.item;
  if (i?.v) return i.cleared === true || (cleared.pending[i.id] === i.v && cleared.talk[i.id] === (i.comment_no ?? 0) && (cleared.waits[i.id] ?? 0) === (i.wait_no ?? 0));
  return cleared.here[n.key] === mark(n);
}

export function clear(rows: Notice[]) {
  cleared.failed = '';
  for (const n of rows) {
    if (n.item?.v) {
      cleared.pending[n.item.id] = n.item.v;
      // 0: no comment yet, so one made before the write still shows the row
      cleared.talk[n.item.id] = n.item.comment_no ?? 0;
      if (n.item.wait_no) cleared.waits[n.item.id] = n.item.wait_no;
      else delete cleared.waits[n.item.id];
    } else cleared.here[n.key] = mark(n);
    batch.push(n.key);
  }
  cleared.undo = batch.length;
  save();
  clearTimeout(timer);
  timer = setTimeout(commit, UNDO_MS);
}

export function undoClear() {
  clearTimeout(timer);
  for (const key of batch) {
    delete cleared.here[key];
    delete cleared.pending[key.slice('item:'.length)];
    delete cleared.talk[key.slice('item:'.length)];
    delete cleared.waits[key.slice('item:'.length)];
  }
  batch = [];
  cleared.undo = 0;
  save();
}

/** The time for an Undo is over: have the server keep the item clears. */
export async function commit() {
  clearTimeout(timer);
  batch = [];
  cleared.undo = 0;
  const items = { ...cleared.pending };
  if (Object.keys(items).length === 0) return;
  const comments = Object.fromEntries(Object.entries(cleared.talk).filter(([id]) => id in items));
  const claims = Object.fromEntries(Object.entries(cleared.waits).filter(([id]) => id in items));
  const op = { op: 'mark_seen', items, ...(Object.keys(comments).length > 0 ? { comments } : {}), ...(Object.keys(claims).length > 0 ? { claims } : {}) };
  const env: CommandEnvelope = { v: 1, mode: 'apply', ops: [op], idempotency_key: `bell-clear-${crypto.randomUUID()}` };
  try {
    await confirmed(postJson<unknown>('/command', env));
    for (const r of light.digest?.needs_flynn.rows ?? []) if (items[r.id] === r.v && comments[r.id] === (r.comment_no ?? 0) && (claims[r.id] ?? 0) === (r.wait_no ?? 0)) r.cleared = true;
  } catch (e) {
    cleared.failed = `Not cleared. ${failText(e)}`;
    void reloadLight();
  }
  for (const [id, v] of Object.entries(items)) {
    if (cleared.pending[id] !== v) continue;
    delete cleared.pending[id];
    delete cleared.talk[id];
    delete cleared.waits[id];
  }
  save();
}

/** Forget what is gone, so the same trouble next time is listed again. Approval ids are never reused. */
export function prune(rows: Notice[]) {
  let gone = false;
  for (const key of Object.keys(cleared.here)) {
    if (key.startsWith('approval:') || rows.some((n) => n.key === key)) continue;
    delete cleared.here[key];
    gone = true;
  }
  if (gone) save();
}
