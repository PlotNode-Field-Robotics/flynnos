// The Tickets list (Portal stage 2B, FT-542): the plain list Flynn uses every
// day, over the item index kept on this device. Pure helpers (no DOM, no
// network) for its filters and its project groups, and the one write it makes:
// a new ticket, sent through the command route as a plan and then an apply of
// that plan, like every other write from the Portal.

import { postJson } from './api';
import { newKey } from './bulk';
import type { CommandEnvelope } from './types';
import type { IndexItem } from './localIndex.svelte';
import { idCompare } from './registry';

/**
 * The statuses that mean a ticket is finished (the Done and Canceled groups of
 * crates/flynnos-tickets/src/kinds.rs). Everything else is open.
 */
export const CLOSED = new Set(['answered', 'canceled', 'done', 'dropped', 'fixed', 'promoted', 'received', 'skipped', 'wont_fix']);

/** Priorities in the order they are offered, most pressing first. */
export const PRIORITIES = ['urgent', 'high', 'normal', 'low', 'none'];

/** The kinds a new ticket may be, `task` first (the default). */
export const NEW_KINDS = ['task', 'idea', 'chore', 'errand', 'bug', 'question', 'purchase', 'maintenance', 'build'];

/** The category of the FlynnOS build's own tickets: what "Hide FlynnOS" hides, with its sub-categories (`flynnos.kernel`). */
export const FLYNNOS_CATEGORY = 'flynnos';

/** Whether a category is FlynnOS's own: `flynnos` or any `flynnos.*` under it. */
export function isFlynnos(category: string | null): boolean {
  return category === FLYNNOS_CATEGORY || (category ?? '').startsWith(`${FLYNNOS_CATEGORY}.`);
}

/**
 * Whether an index item is a ticket the list shows: an `FT-n` id of any
 * ticket kind (task, idea, bug, build...). Epics are left out: they are the
 * group headings.
 */
export function isTicket(i: IndexItem): boolean {
  return /^FT-\d+$/.test(i.id) && i.kind !== 'epic';
}

/** Where the "Hide FlynnOS" choice is kept on this device. */
export const HIDE_KEY = 'flynnos-tickets-hide-flynnos';

/** The status filter: '' is open tickets only (the default), 'all' is every one, anything else is that status. */
export const ALL = 'all';

export interface TicketFilter {
  status: string;
  priority: string;
  category: string;
  /** One ticket kind, or '' for every kind. */
  kind: string;
  hideFlynnos: boolean;
}

export function isOpen(i: IndexItem): boolean {
  return !CLOSED.has(i.status ?? '');
}

/** Whether a ticket passes the filters (the words are applied before this). */
export function passes(i: IndexItem, f: TicketFilter): boolean {
  if (f.status === '' && !isOpen(i)) return false;
  if (f.status !== '' && f.status !== ALL && i.status !== f.status) return false;
  if (f.priority !== '' && (i.priority ?? 'none') !== f.priority) return false;
  if (f.category !== '' && i.category !== f.category) return false;
  if (f.kind !== '' && i.kind !== f.kind) return false;
  if (f.hideFlynnos && isFlynnos(i.category)) return false;
  return true;
}

/** The distinct values of one field among these items, sorted. */
export function present(items: IndexItem[], field: 'category' | 'priority' | 'status' | 'kind'): string[] {
  const seen = new Set<string>();
  for (const i of items) {
    const v = i[field];
    if (v) seen.add(v);
  }
  return [...seen].sort((a, b) => a.localeCompare(b));
}

export interface Group {
  /** The parent's id, or '' for tickets with no project. */
  key: string;
  label: string;
  rows: IndexItem[];
}

/** The words under which a parent's tickets are grouped. */
export function groupLabel(key: string, byId: Map<string, IndexItem>): string {
  if (key === '') return 'No project';
  const p = byId.get(key);
  return p?.title ? `${p.title} (${key})` : key;
}

/**
 * Tickets grouped under their parent (epic or project), in the order they came
 * (the list's sort is kept inside a group). Groups run by the parent's title;
 * "No project" comes last.
 */
export function groupByParent(rows: IndexItem[], byId: Map<string, IndexItem>): Group[] {
  const m = new Map<string, IndexItem[]>();
  for (const r of rows) {
    const k = r.parent ?? '';
    const g = m.get(k);
    if (g) g.push(r);
    else m.set(k, [r]);
  }
  const groups = [...m.entries()].map(([key, rs]) => ({ key, label: groupLabel(key, byId), rows: rs }));
  groups.sort((a, b) => {
    if ((a.key === '') !== (b.key === '')) return a.key === '' ? 1 : -1;
    return a.label.localeCompare(b.label) || idCompare(a.key, b.key);
  });
  return groups;
}

/** One line of the grouped list: a group heading or a ticket. */
export type Line = { head: true; group: Group; open: boolean } | { head: false; item: IndexItem };

/** The groups as lines, leaving out the tickets of a collapsed group. */
export function lines(groups: Group[], collapsed: ReadonlySet<string>): Line[] {
  const out: Line[] = [];
  for (const g of groups) {
    const open = !collapsed.has(g.key);
    out.push({ head: true, group: g, open });
    if (open) for (const item of g.rows) out.push({ head: false, item });
  }
  return out;
}

export interface NewTicket {
  subject: string;
  kind: string;
  category: string;
  priority: string;
}

/** The create op for a new ticket: only the fields filled in are sent. */
export function createOp(t: NewTicket): Record<string, unknown> {
  const fields: Record<string, string> = { subject: t.subject.trim() };
  if (t.category.trim()) fields.category = t.category.trim();
  if (t.priority) fields.priority = t.priority;
  return { op: 'create', kind: t.kind || 'task', fields };
}

/** Make a ticket: plan the create, then apply that plan. Resolves with the new id, or '' if the server named none. */
export async function createTicket(t: NewTicket): Promise<string> {
  const reason = 'new ticket from the Tickets list';
  const planEnv: CommandEnvelope = { v: 1, mode: 'plan', ops: [createOp(t)], idempotency_key: newKey(), reason };
  const p = await postJson<{ plan_id?: unknown }>('/command', planEnv);
  if (typeof p.plan_id !== 'string' || !p.plan_id) throw new Error('the plan is not in a shape this page knows');
  const applyEnv: CommandEnvelope = { v: 1, mode: 'apply', plan_id: p.plan_id, idempotency_key: newKey(), reason };
  const r = await postJson<{ created?: unknown }>('/command', applyEnv);
  const created = Array.isArray(r.created) ? r.created.filter((x): x is string => typeof x === 'string') : [];
  return created[0] ?? '';
}

/** The "Hide FlynnOS" choice kept on this device (off when nothing is kept). */
export function loadHide(): boolean {
  try {
    return localStorage.getItem(HIDE_KEY) === '1';
  } catch {
    return false;
  }
}

export function saveHide(on: boolean) {
  try {
    if (on) localStorage.setItem(HIDE_KEY, '1');
    else localStorage.removeItem(HIDE_KEY);
  } catch {
    // no storage (private mode): the choice lasts for this page only
  }
}
