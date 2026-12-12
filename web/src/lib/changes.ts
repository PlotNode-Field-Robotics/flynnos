// Recent changes and undo by change set (/api/v1/changes). The page shows
// what the server lists and offers Undo only where the server says it may:
// the rights and the 15-minute window are TRON's, not this file's.

import { getJson, postJson } from './api';

export type UndoCode =
  | 'too_late'
  | 'not_permitted'
  | 'not_supported'
  | 'touches_hidden'
  | 'already_undone'
  | 'not_undoable';

export interface ChangeRow {
  /** The receipt, `rc-12`. */
  receipt: string;
  /** What this row showed; sent back with the undo so a stale click is refused. */
  v: string;
  who: { name: string; role: string | null };
  at_ms: number;
  age_s: number;
  /** The reason recorded with the change; null when none was given. */
  why: string | null;
  items: { count: number; sample: { id: string; title: string | null }[] };
  /** What kinds of change it made: update, close, tag, ... */
  actions: string[];
  /** The receipts this change undid (it is an undo). */
  undoes: string[];
  /** The receipt that undid this one. */
  undone_by: string | null;
  undo: { allowed: true; expires_in_s: number } | { allowed: false; code: UndoCode; reason: string };
}

export interface ChangesResponse {
  now_ms: number;
  window_s: number;
  changes: ChangeRow[];
}

export interface UndoResponse {
  ok: boolean;
  applied?: number;
  replayed?: boolean;
}

export function getChanges(signal?: AbortSignal): Promise<ChangesResponse> {
  return getJson<ChangesResponse>('/changes', signal);
}

/** A fresh key for one click: a retry of the same click would reuse it. */
function newKey(): string {
  return `undo-${crypto.randomUUID()}`;
}

/** Undo the change set `receipt` exactly as it was listed (`v`). */
export function undoChange(receipt: string, v: string, key: string = newKey()): Promise<UndoResponse> {
  return postJson<UndoResponse>('/changes/undo', { receipt, v, idempotency_key: key });
}

/** The writer as the page names him: Flynn himself on the Portal is "You". */
export function sayWho(w: { name: string; role: string | null }): string {
  return w.name === 'flynn' && w.role === 'human' ? 'You (Portal)' : w.name;
}
