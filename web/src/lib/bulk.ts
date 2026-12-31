// Edits from the Views screen: a board move and a bulk edit. Both go through
// the Portal command route as a plan first (a dry run that writes nothing and
// answers with a preview) and then an apply of that plan, so the server's
// checks run before anything is written and one apply is one receipt, which
// can be taken back with undo. Nothing here writes on its own: the screen
// calls plan, shows the preview, and calls apply only when the person says so
// (a board move is one item, so it applies at once after its plan).

import { ApiFailure, confirmed, postJson, Unconfirmed } from './api';
import type { CommandEnvelope } from './types';
import type { IndexItem } from './localIndex.svelte';

/** The most items one envelope may carry (the server's ceiling). */
export const MAX_BULK = 200;

export interface Change {
  field: string;
  from: string;
  to: string;
}

export interface PreviewRow {
  id: string;
  changes: Change[];
}

export interface Plan {
  planId: string;
  rows: PreviewRow[];
  warnings: string[];
  /** Every op would leave things as they are (a link that is already there): the server's words for it. Null: the plan changes something. */
  noChange: string | null;
}

const str = (v: unknown): string => (typeof v === 'string' ? v : '');
const shown = (v: unknown): string => (v === null || v === undefined ? '(none)' : typeof v === 'string' ? v : JSON.stringify(v));

/** A fresh key for one request (8 to 128 visible characters). */
export function newKey(): string {
  return `pv-${crypto.randomUUID()}`;
}

/** Whether a row can be edited: only a row with a version can be pinned. */
export const editable = (item: IndexItem): boolean => !!item.v;

/**
 * The update op that sets one field on one item, pinned to the version the
 * page read. An update is never sent unpinned: a row with no version throws.
 */
export function setOp(item: IndexItem, field: string, value: string): Record<string, unknown> {
  if (!item.v) throw new Error(`${item.id} has no version, so it cannot be edited`);
  return { op: 'update', id: item.id, set: { [field]: value }, expected_version: item.v };
}

/** Shape-check a plan answer. Null when it is not one. */
export function parsePlan(raw: unknown): Plan | null {
  if (!raw || typeof raw !== 'object') return null;
  const o = raw as Record<string, unknown>;
  const planId = str(o.plan_id);
  if (!planId) return null;
  const rows: PreviewRow[] = [];
  // one line per item: a reopen and a close of one ticket read as one change (FT-1949)
  const byId = new Map<string, PreviewRow>();
  for (const r of Array.isArray(o.preview) ? (o.preview as Record<string, unknown>[]) : []) {
    if (!r || typeof r !== 'object') continue;
    const changes: Change[] = (Array.isArray(r.changes) ? (r.changes as Record<string, unknown>[]) : [])
      .filter((c) => c && typeof c.field === 'string')
      .map((c) => ({ field: str(c.field), from: shown(c.from), to: shown(c.to) }));
    // a close or a reopen names its status change apart
    const s = r.status as { from?: unknown; to?: unknown } | null | undefined;
    if (s && typeof s === 'object') changes.push({ field: 'status', from: shown(s.from), to: shown(s.to) });
    const id = str(r.id);
    const had = id ? byId.get(id) : undefined;
    if (!had) {
      const row = { id, changes };
      rows.push(row);
      if (id) byId.set(id, row);
      continue;
    }
    for (const c of changes) {
      const before = had.changes.find((x) => x.field === c.field);
      if (before) before.to = c.to;
      else had.changes.push(c);
    }
  }
  const warnings = (Array.isArray(o.warnings) ? (o.warnings as unknown[]) : []).map((w) =>
    w && typeof w === 'object' && typeof (w as { message?: unknown }).message === 'string' ? str((w as { message: string }).message) : shown(w),
  );
  const preview = Array.isArray(o.preview) ? (o.preview as unknown[]) : [];
  const idle = preview.length > 0 && preview.every((r) => !!r && typeof r === 'object' && (r as { no_change?: unknown }).no_change === true);
  const same = (Array.isArray(o.warnings) ? (o.warnings as unknown[]) : []).find(
    (w): w is { message?: unknown } => !!w && typeof w === 'object' && (w as { code?: unknown }).code === 'no_change',
  );
  const noChange = idle ? str(same?.message) || 'It is already so' : null;
  return { planId, rows, warnings, noChange };
}

/** The dry run: validates and previews, writes nothing. */
export async function plan(ops: Record<string, unknown>[], reason: string, signal?: AbortSignal): Promise<Plan> {
  const env: CommandEnvelope = { v: 1, mode: 'plan', ops, idempotency_key: newKey(), reason };
  const p = parsePlan(await postJson<unknown>('/command', env, signal));
  if (!p) throw new Error('the plan is not in a shape this page knows');
  // a plan id used again (a restarted server) starts with no key of its own
  keys.delete(p.planId);
  return p;
}

/** Plans sent with no clear answer, and the key each one went under (FT-1524). */
const keys = new Map<string, string>();

/** The server has neither the plan nor a write under its key any more, so it cannot say what the first try did. */
export class PlanGone extends Unconfirmed {}

/** No clear answer, and asking again would go under a new key: nothing about a safe retry may be promised. */
export class Unpromised extends Unconfirmed {}

type Applied = { receipt?: unknown; created?: unknown };

/**
 * Send one plan's apply. Throws `Unconfirmed` while it is not known whether it
 * was written; the same plan sent again then goes under the same key, so it is
 * never written twice. Any other failure means nothing was written.
 */
async function send(planId: string, reason: string, signal?: AbortSignal): Promise<Applied> {
  const held = keys.get(planId);
  const key = held ?? newKey();
  keys.set(planId, key);
  const env: CommandEnvelope = { v: 1, mode: 'apply', plan_id: planId, idempotency_key: key, reason };
  try {
    const r = await confirmed(postJson<Applied>('/command', env, signal));
    keys.delete(planId);
    return r;
  } catch (e) {
    if (e instanceof ApiFailure && held !== undefined) {
      if (e.code === 'plan_not_found' || e.code === 'plan_expired') {
        keys.delete(planId);
        throw new PlanGone();
      }
      // the server looks the key up before it judges the plan: only a refusal of the plan
      // itself says the first try wrote nothing (signed out or too many says nothing of it)
      if (!(e.status === 422 || (e.status === 409 && e.code !== 'idempotency_key_reused'))) throw new Unconfirmed();
    }
    if (!(e instanceof Unconfirmed)) keys.delete(planId);
    throw e;
  }
}

/** Commit a plan. Resolves with the receipt the server gave. */
export async function apply(planId: string, reason: string, signal?: AbortSignal): Promise<string> {
  return str((await send(planId, reason, signal)).receipt);
}

/** What was asked for and has no clear answer yet, by its ops: the plan it went as. */
const unanswered = new Map<string, string>();

/** Forget a held try of these ops: it is known to be written, so asking for them again is a new change. */
export function forget(ops: Record<string, unknown>[]) {
  unanswered.delete(JSON.stringify(ops));
}

/**
 * Plan, then apply, for a change the person can simply ask for again: while
 * the answer is not known, asking for the same ops sends the same plan under
 * the same key instead of planning a second write.
 */
export async function applyOnce(ops: Record<string, unknown>[], reason: string): Promise<Applied> {
  const asked = JSON.stringify(ops);
  const planId = unanswered.get(asked) ?? (await plan(ops, reason)).planId;
  try {
    const r = await send(planId, reason);
    unanswered.delete(asked);
    // a file taken off may be added again: a held attach would only replay the old one
    if (ops.some((o) => o.op === 'detach')) {
      for (const k of unanswered.keys()) if (k.includes('"op":"attach"')) unanswered.delete(k);
    }
    return r;
  } catch (e) {
    if (e instanceof Unconfirmed && !(e instanceof PlanGone)) unanswered.set(asked, planId);
    else unanswered.delete(asked);
    throw e;
  }
}

/** Take a receipt back: plan the undo, then apply it. */
export async function undo(receipt: string, reason = 'undo from Views'): Promise<void> {
  const p = await plan([{ op: 'undo', receipt }], reason);
  await apply(p.planId, reason);
}

/** What a failed plan or apply means, in plain words. */
export function explain(e: unknown): string {
  if (e instanceof PlanGone) return 'It is not known whether this was saved, and the server cannot tell any more. Look before you try again.';
  if (e instanceof Unconfirmed) return 'No clear answer came back, so it is not known whether this was saved. Look before you try again.';
  if (e instanceof ApiFailure) {
    switch (e.code) {
      case 'conflict':
        return 'Something changed since you picked these. Nothing was written. Reload and try again.';
      case 'plan_expired':
      case 'plan_not_found':
        return 'The preview ran out. Nothing was written. Preview again.';
      case 'invalid_argument':
      case 'refused':
        // the server's own reasons, so the person knows what to fix
        return e.problems.length > 0
          ? `The server refused this: ${e.problems.join('; ')}. Nothing was written.`
          : 'The server refused one of the changes. Nothing was written.';
      case 'sign_in_required':
        return 'You are signed out.';
      default:
        // a refused plan may lead with another code (`illegal_state`: an item is closed)
        if (e.status === 422 && e.problems.length > 0) return `The server refused this: ${e.problems.join('; ')}. Nothing was written.`;
        return `The server said no (${e.status}). Nothing was written.`;
    }
  }
  return 'Could not reach the server. Nothing was written.';
}
