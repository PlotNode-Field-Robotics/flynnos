// What Flynn can do with a waiting item right in the list (FT-2022): "Done"
// hands it back to the agents, "Not now" puts it off to a day. Each is one
// ordinary update through the command route. The row leaves at once and an
// Undo stays for a few seconds; the note for the agents is written only when
// that time is over, so an undone tap leaves no note behind.

import { undo } from './bulk';
import { light, refreshLight } from './light.svelte';
import { addComment, failText, saveOp } from './ticketEdit';
import type { NeedsRow } from './types';

/** How long an Undo stays. */
export const UNDO_MS = 8000;

export const acts = $state<{
  /** The ids being written. */
  busy: Record<string, boolean>;
  /** The last change that can still be taken back. */
  last: { id: string; text: string } | null;
  /** A change that failed, in plain words. */
  failed: string;
}>({ busy: {}, last: null, failed: '' });

let held: { row: NeedsRow; receipt: string; note: string; timer: ReturnType<typeof setTimeout> } | null = null;

function drop(id: string) {
  const w = light.digest?.needs_flynn;
  if (!w?.rows.some((r) => r.id === id)) return;
  w.rows = w.rows.filter((r) => r.id !== id);
  w.total -= 1;
}

function putBack(row: NeedsRow) {
  const w = light.digest?.needs_flynn;
  if (!w || w.rows.some((r) => r.id === row.id)) return;
  w.rows = [row, ...w.rows];
  w.total += 1;
}

/** The time for an Undo is over: write the note. A lost note loses nothing: the change records its reason. */
function settle() {
  if (!held) return;
  const h = held;
  held = null;
  acts.last = null;
  clearTimeout(h.timer);
  void addComment(h.row.id, h.note, `bell-${crypto.randomUUID()}`).catch(() => {});
}

async function change(row: NeedsRow, op: Record<string, unknown>, text: string, note: string) {
  if (acts.busy[row.id]) return;
  settle();
  acts.busy[row.id] = true;
  acts.failed = '';
  const kept = $state.snapshot(row) as NeedsRow;
  try {
    const receipt = await saveOp(op, note);
    drop(row.id);
    held = { row: kept, receipt, note, timer: setTimeout(settle, UNDO_MS) };
    acts.last = { id: row.id, text };
    void refreshLight();
  } catch (e) {
    acts.failed = `${row.id}: ${failText(e)}`;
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

export async function undoLast() {
  if (!held) return;
  const h = held;
  held = null;
  clearTimeout(h.timer);
  acts.last = null;
  try {
    await undo(h.receipt);
    putBack(h.row);
    void refreshLight();
  } catch (e) {
    acts.failed = `${h.row.id} was not undone. ${failText(e)}`;
  }
}

/** The local day `days` from now, as a date field holds it. */
export function dayIn(days: number, now: Date = new Date()): string {
  const d = new Date(now.getFullYear(), now.getMonth(), now.getDate() + days);
  const two = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}`;
}

/** How long it has waited, in whole days or hours. */
export function waited(since: number, now: number = Date.now()): string {
  const hours = Math.floor(Math.max(0, now - since) / 3_600_000);
  if (hours < 1) return 'waiting under an hour';
  if (hours < 24) return hours === 1 ? 'waiting 1 hour' : `waiting ${hours} hours`;
  const days = Math.floor(hours / 24);
  return days === 1 ? 'waiting 1 day' : `waiting ${days} days`;
}
