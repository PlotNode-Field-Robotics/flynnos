// The Tickets list (Portal stage 2B, FT-542): the plain list Flynn uses every
// day, over the item index kept on this device. Pure helpers (no DOM, no
// network) for its filters and its project groups, and the one write it makes:
// a new ticket, sent through the command route as a plan and then an apply of
// that plan, like every other write from the Portal.

import { ApiFailure, Unconfirmed, confirmed, postJson } from './api';
import { newKey, setOp } from './bulk';
import type { Category } from './categories.svelte';
import type { CommandEnvelope } from './types';
import type { IndexItem } from './localIndex.svelte';
import { BLOCKED_BY, linkOp } from './links';
import { day } from './find';
import { idCompare } from './registry';

/**
 * The statuses that mean a ticket is finished (the Done and Canceled groups of
 * crates/flynnos-tickets/src/kinds.rs). Everything else is open.
 */
export const CLOSED = new Set(['answered', 'canceled', 'done', 'dropped', 'fixed', 'promoted', 'received', 'skipped', 'wont_fix']);

/** Priorities in the order they are offered, most pressing first. */
export const PRIORITIES = ['urgent', 'high', 'normal', 'low', 'none'];

/** The category of the FlynnOS build's own tickets: what "Hide FlynnOS" hides, with its sub-categories (`flynnos.kernel`). */
export const FLYNNOS_CATEGORY = 'flynnos';

/** Whether a category is FlynnOS's own: `flynnos` or any `flynnos.*` under it. */
export function isFlynnos(category: string | null): boolean {
  return category === FLYNNOS_CATEGORY || (category ?? '').startsWith(`${FLYNNOS_CATEGORY}.`);
}

/**
 * Whether an index item is a ticket the list shows: an `FT-n` id of any
 * ticket kind (task, idea, bug, build...), epics too (FT-689: the List draws
 * them as group headings, the other layouts as rows and cards).
 */
export function isTicket(i: IndexItem): boolean {
  return /^FT-\d+$/.test(i.id);
}

/** Where the "Hide FlynnOS" choice is kept on this device. */
export const HIDE_KEY = 'flynnos-tickets-hide-flynnos';

/**
 * The status filter: '' is open tickets only (the default), 'all' is every
 * one, a status group (`backlog`, `todo`, `active`, `waiting`, `done`,
 * `canceled`) is the tickets whose status is in that group (FT-667),
 * 'blocked' is the ones an open ticket blocks, whatever their own status
 * (FT-691), and anything else (an older link) is that exact status.
 */
export const ALL = 'all';
export const BLOCKED = 'blocked';

/** Does an open ticket block this one? Worked out by the server; an older one says nothing and no ticket reads as blocked. */
export function isBlocked(i: IndexItem): boolean {
  return i.blockedBy.length > 0 || i.otherBlockers > 0;
}

/** What blocks a ticket, in words ("Blocked by FT-3, FT-4 and 1 more"), or '' when nothing does. */
export function blockedText(by: readonly string[], other: number): string {
  if (by.length === 0) return other > 0 ? `Blocked by ${other} not shown here` : '';
  return `Blocked by ${by.join(', ')}${other > 0 ? ` and ${other} more` : ''}`;
}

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

/** `home` is that category alone; `home.*` is the area and everything under it (FT-1677). */
export function inCategory(category: string | null, want: string): boolean {
  const c = category ?? 'unsorted';
  if (!want.endsWith('.*')) return c === want;
  const top = want.slice(0, -2);
  return c === top || c.startsWith(`${top}.`);
}

/** Whether a ticket passes the filters (the words are applied before this). */
export function passes(i: IndexItem, f: TicketFilter): boolean {
  if (f.status === '' && !isOpen(i)) return false;
  if (f.status === BLOCKED) {
    if (!isBlocked(i)) return false;
  } else if (f.status !== '' && f.status !== ALL) {
    if (isStatusGroup(f.status) ? statusGroup(i.kind, i.status) !== f.status : i.status !== f.status) return false;
  }
  if (f.priority !== '' && (i.priority ?? 'none') !== f.priority) return false;
  if (f.category !== '' && !inCategory(i.category, f.category)) return false;
  if (f.kind !== '' && i.kind !== f.kind) return false;
  // the switch never hides what waits on Flynn (FT-1674): Needs you and its count stay whole
  // and asking for a FlynnOS area by name shows it
  if (f.hideFlynnos && isFlynnos(i.category) && !isFlynnos(f.category) && needsYou(i) !== true) return false;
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
  /** The parent's id, or '' for tickets with no parent epic. */
  key: string;
  /** The parent's title (its id when the copy has no title), or "No epic". */
  title: string;
  /** The words a screen reader hears for the heading: the title and the id. */
  label: string;
  rows: IndexItem[];
}

/** The heading of the tickets with no parent epic (FT-655: "project" read as something else). */
export const NO_EPIC = 'No epic';

/** The words under which a parent's tickets are grouped. */
export function groupLabel(key: string, byId: Map<string, IndexItem>): string {
  if (key === '') return NO_EPIC;
  const p = byId.get(key);
  return p?.title ? `${p.title} (${key})` : key;
}

/** The one group of the list when Kind is Epic: the epics as plain rows. */
export const EPICS_KEY = 'epics';

/**
 * Tickets grouped under their parent (epic or project), in the order they came
 * (the list's sort is kept inside a group). An epic among the rows is a
 * heading, never a row, also with nothing under it and also when it has a
 * parent itself (FT-689). Groups run by the parent's title; "No epic" comes last.
 */
export function groupByParent(rows: IndexItem[], byId: Map<string, IndexItem>): Group[] {
  const m = new Map<string, IndexItem[]>();
  const groupOf = (key: string): IndexItem[] => {
    const had = m.get(key);
    if (had) return had;
    const g: IndexItem[] = [];
    m.set(key, g);
    return g;
  };
  for (const r of rows) {
    if (r.kind === 'epic') groupOf(r.id);
    else groupOf(r.parent ?? '').push(r);
  }
  const groups = [...m.entries()].map(([key, rs]) => ({
    key,
    title: key === '' ? NO_EPIC : byId.get(key)?.title || key,
    label: groupLabel(key, byId),
    rows: rs,
  }));
  groups.sort((a, b) => {
    if ((a.key === '') !== (b.key === '')) return a.key === '' ? 1 : -1;
    return a.title.localeCompare(b.title) || idCompare(a.key, b.key);
  });
  return groups;
}

/**
 * What an epic's group says when no ticket shows in it: it has none, they are
 * pinned under Needs you, or the words and filters leave them out. `children`
 * is everything on this device whose parent is the epic.
 */
export function emptyGroupText(children: readonly IndexItem[], pinned: number): string {
  const n = children.filter((c) => c.kind !== 'epic').length;
  if (n === 0) return children.length > 0 ? 'No tickets of its own, only epics' : 'No tickets yet';
  if (pinned > 0) return pinned === 1 ? '1 ticket, under Needs you above' : `${pinned} tickets, under Needs you above`;
  return n === 1 ? 'Its 1 ticket does not match the filters' : `None of its ${n} tickets match the filters`;
}

// ---- status groups, lanes and the row's words (FT-655) ----

/** The status groups of crates/flynnos-tickets/src/kinds.rs: what colours a status pill. */
export type StatusGroup = 'backlog' | 'todo' | 'active' | 'waiting' | 'done' | 'canceled';

/** Each ticket kind's statuses and their group (kinds.rs, §4.2). */
const STATUS_GROUPS: Record<string, Record<string, StatusGroup>> = {
  idea: { new: 'backlog', exploring: 'active', parked: 'waiting', promoted: 'done', dropped: 'canceled' },
  task: { backlog: 'backlog', todo: 'todo', doing: 'active', waiting: 'waiting', done: 'done', canceled: 'canceled' },
  chore: { todo: 'todo', doing: 'active', done: 'done', skipped: 'canceled' },
  errand: { todo: 'todo', done: 'done', canceled: 'canceled' },
  maintenance: { todo: 'todo', scheduled: 'todo', doing: 'active', waiting_parts: 'waiting', done: 'done', skipped: 'canceled' },
  purchase: { wanted: 'backlog', researching: 'active', ordered: 'waiting', received: 'done', canceled: 'canceled' },
  build: { backlog: 'backlog', todo: 'todo', doing: 'active', review: 'active', waiting: 'waiting', done: 'done', canceled: 'canceled' },
  bug: { new: 'backlog', confirmed: 'todo', fixing: 'active', review: 'active', waiting: 'waiting', fixed: 'done', wont_fix: 'canceled' },
  question: { open: 'todo', asked: 'waiting', answered: 'done', dropped: 'canceled' },
  epic: { backlog: 'backlog', todo: 'todo', active: 'active', done: 'done', canceled: 'canceled' },
};

/** The status groups as the Status filter offers them, in order, with their words (FT-667). */
export const STATUS_GROUP_WORDS: [StatusGroup, string][] = [
  ['backlog', 'Backlog'],
  ['todo', 'To do'],
  ['active', 'Active'],
  ['waiting', 'Waiting'],
  ['done', 'Done'],
  ['canceled', 'Canceled'],
];

export function isStatusGroup(v: string): v is StatusGroup {
  return STATUS_GROUP_WORDS.some(([g]) => g === v);
}

/** The group of a ticket's status, or null when the kind or the status is not one this page knows. */
export function statusGroup(kind: string, status: string | null): StatusGroup | null {
  if (!status) return null;
  return STATUS_GROUPS[kind]?.[status] ?? null;
}

/**
 * How a status is set from a list or a board (FT-1940). A ticket is closed
 * exactly when its status is a finished one (rule TK-001), so an update never
 * crosses that line: into a finished status is a `close`, out of it a
 * `reopen`. From done to canceled or back it is `recut`, a reopen and a close
 * in one plan, or the old resolution would stay. The server picks the
 * resolution from the status. A move this page knows neither end of is a plain
 * update; a finished ticket is never updated out of its status.
 */
export function statusMove(item: IndexItem, status: string): 'close' | 'reopen' | 'recut' | 'update' {
  const to = statusGroup(item.kind, status);
  if (to === null && statusGroup(item.kind, item.status) === null) return 'update';
  const was = CLOSED.has(item.status ?? '');
  if (CLOSED.has(status) !== was) return was ? 'reopen' : 'close';
  return was && statusGroup(item.kind, item.status) !== to ? 'recut' : 'update';
}

export function statusOps(item: IndexItem, status: string): Record<string, unknown>[] {
  const move = statusMove(item, status);
  if (move === 'update') return [setOp(item, 'status', status)];
  if (!item.v) throw new Error(`${item.id} has no version, so it cannot be edited`);
  const at = { id: item.id, expected_version: item.v };
  if (move === 'recut') return [{ op: 'reopen', ...at }, { op: 'close', status, ...at }];
  return [{ op: move, status, ...at }];
}

/**
 * A move of an open question that only its own page can make: finishing it
 * takes the owner's answer or a reason (TK-015, TK-016), and only an ask
 * makes it `asked`.
 */
export function needsItsPage(item: IndexItem, status: string): boolean {
  return item.kind === 'question' && item.status !== status && !CLOSED.has(item.status ?? '') && (CLOSED.has(status) || status === 'asked');
}

/** A status as words: `waiting_parts` reads "waiting parts". */
export function statusWord(status: string): string {
  return status.replace(/_/g, ' ');
}

// The list's own row fields (FT-654: lane, needs_you, category and area
// labels; due and waiting_on when a server sends them). They are read
// defensively: a copy from an older server or web build has none of them.
function textOf(i: IndexItem, name: string): string | null {
  const v = (i as unknown as Record<string, unknown>)[name];
  return typeof v === 'string' && v !== '' ? v : null;
}

/** The server's lane of a ticket (`needs_flynn`, `blocked_waiting`, `ideas`, `todo`, `in_progress`, `done`), or null. */
export function laneField(i: IndexItem): string | null {
  return textOf(i, 'lane');
}

/** The ticket's due date (`2026-12-13`), when the row carries it. */
export function dueOf(i: IndexItem): string | null {
  return textOf(i, 'due');
}

/** What the ticket waits on, when the row carries it. */
export function waitingOf(i: IndexItem): string | null {
  return textOf(i, 'waitingOn');
}

/**
 * Is what the ticket asks of him put off past `today`? A `start` still ahead,
 * or (not for an asked question) a `due` more than three days out. The row's
 * lane is worked out without a clock and kept on this device, so the dates are
 * read here (crates/flynnos-tickets/src/computed.rs, `lane_on`).
 */
export function putOff(i: IndexItem, today: string, now = Date.now()): boolean {
  const start = i.start;
  if (start) {
    // a time may carry a zone name in brackets, which Date cannot read
    if (start.length > 10 ? Date.parse(start.split('[')[0]!) > now : start > today) return true;
  }
  const due = dueOf(i);
  return due !== null && !(i.kind === 'question' && i.status === 'asked') && !dueSoon(due, today);
}

/**
 * Does the ticket need Flynn? Only from what the server says: it says
 * `needs_you` (waiting on the owner), or its lane is `needs_flynn` (an asked
 * question too), and it is not put off. Null when the server sent neither (an
 * older server): nothing is guessed.
 */
export function needsYou(i: IndexItem, today = day(Date.now()) ?? ''): boolean | null {
  const n = (i as unknown as Record<string, unknown>).needsYou;
  const lane = laneField(i);
  if (n === true || lane === 'needs_flynn') return !putOff(i, today);
  if (typeof n === 'boolean' || lane !== null) return false;
  return null;
}

/** The lane pills over the list (All is no lane). */
export const LANES = [
  { id: 'needs', label: 'Needs you' },
  // the server's lane holds both: a waiting status, and any ticket an open one blocks (FT-691)
  { id: 'waiting', label: 'Blocked or waiting' },
  { id: 'progress', label: 'In progress' },
  { id: 'ready', label: 'Ready' },
  // lane `ideas` is the backlog: it holds tasks and builds not started too, so it reads Backlog
  { id: 'ideas', label: 'Backlog' },
] as const;

export type LaneId = (typeof LANES)[number]['id'];

export function isLane(v: string): v is LaneId {
  return LANES.some((l) => l.id === v);
}

/**
 * The lane pill a ticket counts under: the server's lane when it sends one
 * (crates/flynnos-tickets/src/computed.rs, `lane_of`), else its status group
 * (waiting, active, todo, backlog). Null for a finished ticket or one this
 * page cannot place.
 */
export function laneOf(i: IndexItem): LaneId | null {
  if (needsYou(i) === true) return 'needs';
  switch (laneField(i)) {
    // put off (needsYou said no): it counts under its status group below
    case 'needs_flynn':
      break;
    case 'blocked_waiting':
      return 'waiting';
    case 'in_progress':
      return 'progress';
    case 'todo':
      return 'ready';
    case 'ideas':
      return 'ideas';
    case 'done':
      return null;
  }
  switch (statusGroup(i.kind, i.status)) {
    case 'waiting':
      return 'waiting';
    case 'active':
      return 'progress';
    case 'todo':
      return 'ready';
    case 'backlog':
      return 'ideas';
    default:
      return null;
  }
}

/** A category as words: the label the server sends, else its code. */
export function areaOf(i: IndexItem): string {
  return textOf(i, 'categoryLabel') ?? textOf(i, 'areaLabel') ?? i.category ?? '';
}

/** Who made a ticket, as words: "Flynn", an agent's name, or '' when not known. */
export function makerOf(i: IndexItem): string {
  return i.createdBy === 'flynn' ? 'Flynn' : (i.createdBy ?? '');
}

/** The words for each category code the copy holds: the server's label, else the code itself. */
export function areaLabels(items: IndexItem[]): Map<string, string> {
  const m = new Map<string, string>();
  for (const i of items) {
    if (!i.category) continue;
    const label = textOf(i, 'categoryLabel') ?? textOf(i, 'areaLabel');
    if (label) m.set(i.category, label);
    else if (!m.has(i.category)) m.set(i.category, i.category);
  }
  return m;
}

/** The words for each code: the server's list (hidden ones too) over the ones the tickets on this device carry. */
export function withLabels(base: ReadonlyMap<string, string>, list: Category[] | null): Map<string, string> {
  return new Map([...base, ...(list ?? []).map((c): [string, string] => [c.code, c.label])]);
}

/** One top-level area in the Area filter: its label and its category codes (the area itself first, then its sub-areas). */
export interface AreaGroup {
  top: string;
  label: string;
  codes: string[];
}

/**
 * The Area filter's choices grouped by top-level area (FT-667): `flynnos`
 * and `flynnos.kernel` sit under FlynnOS. Groups run by label; inside one the
 * area itself comes first, then its sub-areas by label. `hide` leaves out the
 * FlynnOS ones (Hide FlynnOS), except a picked code.
 */
export function areaGroups(codes: string[], items: IndexItem[], labels: Map<string, string>, hide: boolean, picked = ''): AreaGroup[] {
  const topLabel = new Map<string, string>();
  for (const i of items) {
    if (!i.category) continue;
    const top = i.category.split('.')[0]!;
    const a = textOf(i, 'areaLabel');
    if (top !== i.category && a && !topLabel.has(top)) topLabel.set(top, a);
  }
  const m = new Map<string, string[]>();
  for (const c of codes) {
    if (hide && isFlynnos(c) && c !== picked) continue;
    const top = c.split('.')[0]!;
    const g = m.get(top);
    if (g) g.push(c);
    else m.set(top, [c]);
  }
  const word = (c: string) => labels.get(c) ?? c;
  return [...m.entries()]
    .map(([top, cs]) => ({
      top,
      label: labels.get(top) ?? topLabel.get(top) ?? top,
      codes: cs.sort((a, b) => (a === top ? -1 : b === top ? 1 : word(a).localeCompare(word(b)))),
    }))
    .sort((a, b) => a.label.localeCompare(b.label));
}

const SHORT_DAY = new Intl.DateTimeFormat('en-US', { month: 'short', day: 'numeric', timeZone: 'UTC' });

/**
 * Is a due date (`2026-12-13`) close: overdue, or within three days of
 * `today` (`2026-12-11`)? The list and table show such a date in amber.
 */
export function dueSoon(due: string, today: string): boolean {
  const d = /^(\d{4})-(\d{2})-(\d{2})/.exec(due);
  const t = /^(\d{4})-(\d{2})-(\d{2})/.exec(today);
  if (!d || !t) return false;
  const at = (m: RegExpExecArray) => Date.UTC(Number(m[1]), Number(m[2]) - 1, Number(m[3]));
  return at(d) - at(t) <= 3 * 86_400_000;
}

/** A due date (`2026-12-13`) as "Dec 13"; anything else as it came. */
export function dueText(due: string): string {
  const m = /^(\d{4})-(\d{2})-(\d{2})/.exec(due);
  if (!m) return due;
  const t = Date.UTC(Number(m[1]), Number(m[2]) - 1, Number(m[3]));
  return Number.isNaN(t) ? due : SHORT_DAY.format(t);
}

/** What a ticket waits on, as a hint: the owner is "you". */
export function waitingText(w: string): string {
  return w.trim() === 'owner' ? 'you' : w.trim();
}

/** The clock time of a sync, "18:42". */
export function clockText(ms: number): string {
  const d = new Date(ms);
  return `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
}

export interface NewTicket {
  subject: string;
  kind: string;
  category: string;
  priority: string;
  /** The kind's status; '' (or the kind's first, its default) is not sent. */
  status?: string;
  tags?: string[];
  /** The parent epic's id (FT-n). */
  parent?: string;
  /** A day, `2026-12-13`. */
  due?: string;
  waiting_on?: string;
  /** Markdown. */
  body?: string;
  /** The ids of the tickets that block it (FT-691). */
  blocked_by?: string[];
}

/** A kind's statuses in the kind's own order (its first is the default), from crates/flynnos-tickets/src/kinds.rs. */
export function statusesOf(kind: string): string[] {
  return Object.keys(STATUS_GROUPS[kind] ?? {});
}

/** The most tags a ticket takes (the server's SlugList limit). */
export const MAX_TAGS = 20;

/** The longest tag the server takes. */
const MAX_TAG_CHARS = 40;

/** Tags typed as words, commas or spaces between them, made into slugs, each once: a-z, 0-9 and dashes only, as the server takes them (an underscore becomes a dash). */
export function tagSlugs(text: string): string[] {
  const out: string[] = [];
  for (const raw of text.split(/[,\s]+/)) {
    const s = raw
      .toLowerCase()
      .replace(/[^a-z0-9-]+/g, '-')
      .replace(/-{2,}/g, '-')
      .replace(/^-+/, '')
      .slice(0, MAX_TAG_CHARS)
      .replace(/-+$/, '');
    if (s && !out.includes(s)) out.push(s);
  }
  return out;
}

/** The create op for a new ticket: only the fields filled in are sent. */
export function createOp(t: NewTicket): Record<string, unknown> {
  const kind = t.kind || 'task';
  const fields: Record<string, unknown> = { subject: t.subject.trim() };
  if (t.status && t.status !== statusesOf(kind)[0]) fields.status = t.status;
  if (t.category.trim()) fields.category = t.category.trim();
  if (t.priority) fields.priority = t.priority;
  if (t.tags && t.tags.length > 0) fields.tags = t.tags;
  if (t.due?.trim()) fields.due = t.due.trim();
  if (t.waiting_on?.trim()) fields.waiting_on = t.waiting_on.trim();
  if (t.body?.trim()) fields.body = t.body;
  const op: Record<string, unknown> = { op: 'create', kind, fields };
  if (t.parent) op.parent = t.parent;
  return op;
}

/** The ops of one plan for a new ticket: the create, then a link from each ticket that blocks it. */
export function createOps(t: NewTicket): Record<string, unknown>[] {
  const op = createOp(t);
  const by = t.blocked_by ?? [];
  if (by.length === 0) return [op];
  const me = '$new';
  return [{ ...op, as: me }, ...by.map((id) => linkOp(me, BLOCKED_BY, id))];
}

const CREATE_REASON = 'new ticket from the Tickets list';

/**
 * One try at making a ticket (FT-694): the plan the server holds and the key
 * its apply is sent under. The server keeps the key with what it wrote, also
 * past the plan's ten minutes and a restart, so the same try sent again gives
 * the first ticket back and never makes a second one.
 */
export interface Attempt {
  planId: string;
  key: string;
  /** What was asked for (`contentOf`), to see whether the form still says the same. */
  content: string;
  subject: string;
}

/** What a create asks for, as one comparable string. */
export const contentOf = (t: NewTicket): string => JSON.stringify(createOps(t));

/** The server has neither the plan nor a write under its key. It may still have stopped in the middle of that write. */
export class PlanGone extends Unconfirmed {}

/** What leaving the New ticket form asks. `maybe` is the subject of a ticket that may have been made already ('' for none). */
export const leaveQuestion = (maybe: string): string =>
  maybe
    ? `“${maybe}” may already have been made. Check the list of tickets before you make it again. Leave this form? What you typed is lost.`
    : 'Discard this new ticket? What you typed is lost.';

/** Check a new ticket and its links as one plan. Writes nothing. */
export async function planTicket(t: NewTicket): Promise<Attempt> {
  const reason = CREATE_REASON;
  const planEnv: CommandEnvelope = { v: 1, mode: 'plan', ops: createOps(t), idempotency_key: newKey(), reason };
  const p = await postJson<{ plan_id?: unknown }>('/command', planEnv);
  if (typeof p.plan_id !== 'string' || !p.plan_id) throw new Error('the plan is not in a shape this page knows');
  return { planId: p.plan_id, key: newKey(), content: contentOf(t), subject: t.subject.trim() };
}

/**
 * Make the ticket and its links, all or nothing. `again` says this try was
 * sent before and its outcome is not known. Resolves with the new id, or ''
 * if the server named none. Throws `Unconfirmed` while it is not known
 * whether the ticket was made; any other failure means nothing was written.
 */
export async function sendTicket(a: Attempt, again: boolean): Promise<string> {
  const env: CommandEnvelope = { v: 1, mode: 'apply', plan_id: a.planId, idempotency_key: a.key, reason: CREATE_REASON };
  let r: { created?: unknown };
  try {
    r = await confirmed(postJson<{ created?: unknown }>('/command', env));
  } catch (e) {
    if (again && e instanceof ApiFailure) {
      if (e.code === 'plan_not_found' || e.code === 'plan_expired') throw new PlanGone();
      // the server looks the key up before it judges the plan, so a refusal of the plan itself
      // says the first try wrote nothing; any other answer (signed out, too many) says nothing of it
      const judged = e.status === 422 || (e.status === 409 && e.code !== 'idempotency_key_reused');
      if (!judged) throw new Unconfirmed();
    }
    throw e;
  }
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
