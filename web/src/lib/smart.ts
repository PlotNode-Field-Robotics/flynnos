// Smart filters: named questions over the whole store ("Blocked on me",
// "Due this week"), run by the server from `find` filters kept as data
// (GET /api/v1/smart, GET /api/v1/smart/{id}). The page names none of them: it
// shows what the server lists, and a run answers with index rows (the same
// allowlisted shape as the local index), so a smart filter shows no more than
// the index holds. Nothing is drawn when the server does not answer (RL-16).

import { getJson } from './api';
import { indexItemOf, type IndexItem } from './localIndex.svelte';

export interface SmartDef {
  id: string;
  label: string;
}

export interface SmartRun {
  id: string;
  label: string;
  /** Rows the filter matched, before the server cut the answer. */
  total: number;
  truncated: boolean;
  rows: IndexItem[];
}

const str = (v: unknown): string => (typeof v === 'string' ? v : '');

/** Shape-check the list. Anything it cannot read is left out. */
export function parseSmartList(raw: unknown): SmartDef[] {
  const list = raw && typeof raw === 'object' ? (raw as { filters?: unknown }).filters : null;
  if (!Array.isArray(list)) return [];
  const out: SmartDef[] = [];
  for (const f of list as Record<string, unknown>[]) {
    if (f && str(f.id) !== '') out.push({ id: str(f.id), label: str(f.label) || str(f.id) });
  }
  return out;
}

/** Shape-check a run. Null when it is not one. */
export function parseSmartRun(raw: unknown): SmartRun | null {
  if (!raw || typeof raw !== 'object') return null;
  const o = raw as Record<string, unknown>;
  if (!Array.isArray(o.rows)) return null;
  const rows: IndexItem[] = [];
  for (const r of o.rows as Record<string, unknown>[]) {
    const item = indexItemOf(r);
    if (item) rows.push(item);
  }
  return {
    id: str(o.id),
    label: str(o.label),
    total: typeof o.total === 'number' ? o.total : rows.length,
    truncated: o.truncated === true,
    rows,
  };
}

export async function fetchSmartList(signal?: AbortSignal): Promise<SmartDef[]> {
  return parseSmartList(await getJson<unknown>('/smart', signal));
}

export async function fetchSmart(id: string, signal?: AbortSignal): Promise<SmartRun> {
  const run = parseSmartRun(await getJson<unknown>(`/smart/${encodeURIComponent(id)}`, signal));
  if (!run) throw new Error('smart filter answer is not in a shape this page knows');
  return run;
}
