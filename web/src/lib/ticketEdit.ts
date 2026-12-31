// Editing a ticket on its own page (FT-542). Every save is one command
// through the Portal command route, the same path as the Views bulk edit
// (lib/bulk.ts): a plan (the server's own checks, nothing written) and then
// the apply of that plan, pinned to the version the page read. A comment is
// its own append-only write (never versioned), so it is applied at once.

import { ApiFailure, confirmed, postJson, Unconfirmed } from './api';
import { applyOnce, PlanGone, Unpromised } from './bulk';
import type { ItemChange, ItemField, ItemHistoryEntry, ItemResponse } from './item';
import type { FieldDef } from './registry';
import type { CommandEnvelope } from './types';

/** The fields a ticket's page lets Flynn change, in the order they are offered. */
export const EDITABLE = ['status', 'priority', 'category', 'tags', 'due', 'start', 'planned', 'waiting_on', 'body'] as const;

/** The field names a heading can come from, as the server picks them (portal_find TITLE_FIELDS). */
export const TITLE_FIELDS = ['title', 'subject', 'name'] as const;

/** How a field is edited on the page. */
export type Editor = 'select' | 'date' | 'tags' | 'markdown' | 'text';

/** Only tickets (FT-n) are edited here; a Codex article keeps its reader. */
export function canEdit(item: ItemResponse): boolean {
  return item.id.startsWith('FT-') && !item.article;
}

/** The field the heading is stored in: the first title field the item or its kind has. */
export function titleField(item: ItemResponse, defs: readonly FieldDef[]): string {
  const have = new Set([...item.fields.map((f) => f.name), ...defs.map((d) => d.name)]);
  return TITLE_FIELDS.find((n) => have.has(n)) ?? 'subject';
}

/**
 * The editable fields of this item: those the kind lists (from the registry),
 * or, with no registry, those the item already holds. Nothing is offered that
 * the server did not name.
 */
export function editableNames(item: ItemResponse, defs: readonly FieldDef[]): string[] {
  const have = new Set([...item.fields.map((f) => f.name), ...defs.map((d) => d.name)]);
  return EDITABLE.filter((n) => have.has(n));
}

const DAY = /^\d{4}-\d{2}-\d{2}$/;

/** How to edit a field: from the kind's registry entry, then the item's own type word. */
export function editorFor(name: string, def: FieldDef | undefined, f: ItemField | undefined, value: string): Editor {
  if (def?.options && def.options.length > 0) return 'select';
  if (name === 'body' || def?.type === 'markdown' || f?.type === 'markdown') return 'markdown';
  if (name === 'tags' || def?.type === 'tags' || f?.type === 'list') return 'tags';
  // a date picker only for a plain day: a stored time stays editable as text
  if ((def?.type === 'date' || f?.type === 'date') && (value === '' || DAY.test(value))) return 'date';
  return 'text';
}

/** The value as the editor holds it (text). Tags are one comma-separated line. */
export function draftOf(f: ItemField | undefined): string {
  const v = f?.value;
  if (v === null || v === undefined) return '';
  if (Array.isArray(v)) return v.map((x) => (typeof x === 'string' ? x : JSON.stringify(x))).join(', ');
  if (typeof v === 'string' || typeof v === 'number') return String(v);
  return JSON.stringify(v);
}

/** A comma-separated line as a tag list: trimmed, no blanks, no repeats. */
export function tagsOf(text: string): string[] {
  const out: string[] = [];
  for (const t of text.split(',').map((s) => s.trim())) if (t && !out.includes(t)) out.push(t);
  return out;
}

/**
 * The update op for one field, pinned to `v`. An empty value unsets the field
 * (never for the heading, which is required). Null when nothing would change.
 */
export function updateOp(id: string, v: string, name: string, editor: Editor, draft: string, before: string): Record<string, unknown> | null {
  const value: unknown = editor === 'tags' ? tagsOf(draft) : editor === 'markdown' ? draft : draft.trim();
  const was: unknown = editor === 'tags' ? tagsOf(before) : editor === 'markdown' ? before : before.trim();
  if (JSON.stringify(value) === JSON.stringify(was)) return null;
  const empty = Array.isArray(value) ? value.length === 0 : value === '';
  if (empty) return { op: 'update', id, expected_version: v, unset: [name] };
  return { op: 'update', id, expected_version: v, set: { [name]: value } };
}

/**
 * Plan one op, then apply that plan: one recorded change. Resolves with the
 * receipt. Asking again after a lost answer sends the same apply (FT-1524).
 */
export async function saveOp(op: Record<string, unknown>, reason: string): Promise<string> {
  const { receipt } = await applyOnce([op], reason);
  return typeof receipt === 'string' ? receipt : '';
}

/**
 * Add a comment: one append-only write, applied at once. The caller keeps
 * `key` for the same text until it succeeds: a retry after a lost reply is
 * then a replay, never a second comment.
 */
export async function addComment(id: string, body: string, key: string): Promise<void> {
  const env: CommandEnvelope = { v: 1, mode: 'apply', ops: [{ op: 'comment', id, body }], idempotency_key: key };
  await confirmed(postJson<unknown>('/command', env));
}

/** Did the server refuse because the item changed since the page read it? */
export function isConflict(e: unknown): boolean {
  return e instanceof ApiFailure && e.code === 'conflict';
}

/** A failed save in one plain line. "Nothing was saved" only when that is known. */
export function failText(e: unknown): string {
  if (e instanceof PlanGone) return 'It is not known whether this was saved, and the server cannot tell any more. Look before you try again.';
  if (e instanceof Unpromised) return 'No clear answer came back, so it is not known whether this was saved. Look at what is shown before you try again.';
  if (e instanceof Unconfirmed) return 'No clear answer came back, so it is not known whether this was saved. Trying the same thing again is safe: it is not written twice.';
  if (e instanceof ApiFailure) {
    if (e.code === 'sign_in_required') return 'You are signed out. Nothing was saved.';
    if (e.status === 422 || e.code === 'invalid_argument' || e.code === 'refused') {
      // the server's own words, when it gave them (a kind change it cannot make says why)
      if (e.problems.length > 0) {
        const said = e.problems.map((p) => p.replace(/^[A-Z]{1,4}-\d+:\s*/, '').replace(/[.\s]+$/, '')).join('; ');
        return `The server refused it: ${said}. Nothing was saved.`;
      }
      return 'The server refused that value. Nothing was saved.';
    }
    return `The server said no (${e.status}). Nothing was saved.`;
  }
  return 'Could not reach the server. Nothing was saved.';
}

/** Codes whose plain word is not just the code with a capital (FT-662). */
const WORDS: Record<string, string> = { todo: 'To do', wont_fix: "Won't fix", none: 'None' };

/**
 * A stored code (a status, a priority, a kind) as a word to read: "todo" is
 * "To do", "waiting_parts" is "Waiting parts". The code is what is stored and
 * sent; this is only how it is drawn.
 */
export function codeWord(code: string): string {
  if (!code) return '';
  const w = WORDS[code];
  if (w) return w;
  const s = code.replace(/_/g, ' ');
  return s.charAt(0).toUpperCase() + s.slice(1);
}

/** The status word's group (crates/flynnos-tickets/src/kinds.rs), for its colour only. */
export const TONE: Record<string, string> = {
  new: 'backlog', backlog: 'backlog', wanted: 'backlog',
  open: 'todo', todo: 'todo', scheduled: 'todo', confirmed: 'todo',
  doing: 'active', active: 'active', exploring: 'active', researching: 'active', fixing: 'active', review: 'active',
  waiting: 'waiting', waiting_parts: 'waiting', parked: 'waiting', asked: 'waiting', ordered: 'waiting',
  done: 'done', promoted: 'done', received: 'done', fixed: 'done', answered: 'done',
  canceled: 'canceled', dropped: 'canceled', skipped: 'canceled', wont_fix: 'canceled',
};

/** `waiting_on` naming the owner and nothing more. */
export function isOwner(v: unknown): boolean {
  return typeof v === 'string' && /^(owner|flynn)$/i.test(v.trim());
}

/** A field name as a label: `body` reads "Description", `waiting_on` "Waiting on". */
export function fieldLabel(name: string): string {
  if (name === 'body') return 'Description';
  const s = name.replace(/_/g, ' ');
  return s.charAt(0).toUpperCase() + s.slice(1);
}

/** One value of a history change as a word: none is a dash, codes read as words. */
function changeValue(field: string, v: ItemChange['from'], label?: string | null): string {
  if (v === null || v === undefined || v === '') return '—';
  if (label) return label;
  if (typeof v === 'boolean') return v ? 'Yes' : 'No';
  const s = String(v);
  if (field === 'status' || field === 'priority' || field === 'kind') return codeWord(s);
  if (field === 'waiting_on' && isOwner(s)) return 'you';
  return s;
}

/**
 * One field's change as a line (FT-673): "Status: Backlog → To do",
 * "Tags: + ui-test, scratch − home", "Description edited".
 */
export function changeText(c: ItemChange): string {
  const name = fieldLabel(c.field);
  if (c.edited) return `${name} edited`;
  if (c.added || c.removed) {
    const parts: string[] = [];
    if (c.added?.length) parts.push(`+ ${c.added.join(', ')}`);
    if (c.removed?.length) parts.push(`− ${c.removed.join(', ')}`);
    return `${name}: ${parts.join(' ')}`;
  }
  return `${name}: ${changeValue(c.field, c.from, c.from_label)} → ${changeValue(c.field, c.to, c.to_label)}`;
}

/** The fields whose changes show in the Activity tab as small lines (FT-673). */
export const ACTIVITY_FIELDS = ['status', 'priority', 'tags', 'kind', 'body'];

/** The changes of a history entry the Activity tab shows (none from an older server). */
export function activityChanges(h: ItemHistoryEntry): ItemChange[] {
  return (h.changes ?? []).filter((c) => ACTIVITY_FIELDS.includes(c.field));
}

/** Does this history entry show in the Activity tab? */
export function inActivity(h: ItemHistoryEntry): boolean {
  if (h.what === 'closed' || h.what === 'reopened') return true;
  // an older server sends only the names
  if (!h.changes) return h.fields.includes('status');
  return activityChanges(h).length > 0;
}
