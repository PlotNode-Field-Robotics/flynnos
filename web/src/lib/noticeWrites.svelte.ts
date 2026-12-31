// What Flynn can do with a waiting item right in the list (FT-2022): "Done"
// hands it back to the agents, "Not now" puts it off to a day. Each is one
// ordinary update through the command route. The row leaves at once and an
// Undo stays for a few seconds; the note for the agents is written only when
// that time is over, so an undone tap leaves no note behind.

import { SvelteMap } from 'svelte/reactivity';
import { ApiFailure, Unconfirmed } from './api';
import { undo } from './bulk';
import { light, refreshLight, reloadLight } from './light.svelte';
import { addComment, failText, isConflict, saveOp } from './ticketEdit';
import type { NeedsRow } from './types';

/** How long an Undo stays. */
export const UNDO_MS = 8000;

export const acts = $state<{
  /** The ids being written. */
  busy: Record<string, boolean>;
  /** The changes that can still be taken back, one per item. */
  undos: { id: string; text: string }[];
  /** A change that failed, in plain words. */
  failed: string;
}>({ busy: {}, undos: [], failed: '' });

interface Held {
  receipt: string;
  note: string;
  text: string;
  timer: ReturnType<typeof setTimeout>;
}

/** What can still be taken back, by item id: two rows never share a slot. */
const held = new SvelteMap<string, Held>();

function drop(id: string) {
  const w = light.digest?.needs_flynn;
  const row = w?.rows.find((r) => r.id === id);
  if (!w || !row) return;
  w.rows = w.rows.filter((r) => r.id !== id);
  if (!row.cleared) w.total -= 1;
}

/** Take an item's Undo away and give back what was held for it. */
function take(id: string): Held | undefined {
  const h = held.get(id);
  if (!h) return undefined;
  clearTimeout(h.timer);
  held.delete(id);
  acts.undos = acts.undos.filter((u) => u.id !== id);
  return h;
}

function offer(id: string, h: Omit<Held, 'timer'>) {
  take(id);
  held.set(id, { ...h, timer: setTimeout(() => settle(id), UNDO_MS) });
  acts.undos = [...acts.undos, { id, text: h.text }];
}

/** The time for an Undo is over: write the note. A lost note loses nothing: the change records its reason. */
function settle(id: string) {
  const h = take(id);
  if (h) void addComment(id, h.note, `bell-${crypto.randomUUID()}`).catch(() => {});
}

async function change(row: NeedsRow, op: Record<string, unknown>, text: string, note: string) {
  if (acts.busy[row.id]) return;
  acts.busy[row.id] = true;
  acts.failed = '';
  settle(row.id);
  try {
    const receipt = await saveOp(op, note);
    drop(row.id);
    offer(row.id, { receipt, note, text });
    void refreshLight();
  } catch (e) {
    if (isConflict(e) || (e instanceof ApiFailure && e.status === 409)) {
      acts.failed = `${row.id} changed since this list was read, so nothing was saved. It has been read again: look, then try again.`;
      await reloadLight();
    } else {
      acts.failed = `${row.id}: ${failText(e)}`;
    }
  } finally {
    delete acts.busy[row.id];
  }
}
/** His part is done: stop waiting on him and hand it back. */
export function markDone(row: NeedsRow) {
  const op = { op: 'update', id: row.id, expected_version: row.v, unset: ['waiting_on'], ...(row.back ? { set: { status: row.back } } : {}) };
  return change(row, op, `${row.id} handed back.`, 'Flynn pressed Done in the Portal: his part is done, it is back with the agents.');
}

/** Put it off to `day` (`2026-12-31`): it leaves the list until then. */
export function notNow(row: NeedsRow, day: string) {
  const op = { op: 'update', id: row.id, expected_version: row.v, set: { start: day } };
  return change(row, op, `${row.id} put off to ${day}.`, `Flynn pressed Not now in the Portal: ask him again on ${day}.`);
}

export async function undoChange(id: string) {
  const h = take(id);
  if (!h) return;
  acts.busy[id] = true;
  acts.failed = '';
  try {
    await undo(h.receipt, 'Undo in the Portal waiting list');
    // the row comes back from the server, with its new version
    await reloadLight();
  } catch (e) {
    if (e instanceof Unconfirmed) {
      // it may have been taken back: write no note that says otherwise
      acts.failed = `${id}: no clear answer to Undo. Open it and look before you do anything else.`;
    } else if (isConflict(e) || (e instanceof ApiFailure && (e.status === 409 || e.status === 422))) {
      // refused, mostly because the item moved on: the held note may no longer be true
      acts.failed = `${id} was not undone, it may have changed since. ${failText(e)}`;
    } else {
      // not taken back and not refused (no connection, a busy server, too many
      // tries, signed out): offer Undo again, and write its note if he leaves it
      offer(id, h);
      acts.failed = `${id} was not undone. ${failText(e)}`;
    }
    await reloadLight();
  } finally {
    delete acts.busy[id];
  }
}
