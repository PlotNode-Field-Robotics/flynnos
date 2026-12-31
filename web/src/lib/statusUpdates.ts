// The status updates (GET /api/v1/status-updates, FT-677): short dated notes
// of what was done since the last one, newest first, the whole log a page at
// a time. Claude writes them over the MCP; the Portal reads them.

import { getJson } from './api';

export type Health = 'on_track' | 'at_risk' | 'off_track' | 'complete';

/** One fact of a drawn body, and the record it came from. */
export interface DrawnLine {
  text: string;
  ref: string;
}

export interface DrawnRow {
  id: string;
  /** Empty for a record that may not be opened (a voided one). */
  title: string;
  lines: DrawnLine[];
  /** Lines left out. */
  more?: number;
}

export interface DrawnSection {
  key: string;
  title: string;
  rows: DrawnRow[];
  /** Rows left out. */
  more?: number;
}

/** A body worked out from the ledger (FT-1913). */
export interface Drawn {
  sections: DrawnSection[];
  /** Present when rows were left out to keep the reply small. */
  cut?: string;
}

export interface StatusUpdate {
  id: string;
  at_ms: number;
  who: { name: string; role: string | null };
  title: string | null;
  health: Health | null;
  /** Markdown. */
  body: string | null;
  /** Who corrected it last, and when; null when nobody did. */
  edited: { at_ms: number; by: string } | null;
  items: { id: string; kind: string; title: string | null }[];
  /** The writer's own view; absent when none was written. */
  judgement?: string;
  /** Only on an update written with a range and no body. */
  drawn?: Drawn;
  /** Such an update, older than the newest few, which alone are drawn. */
  drawn_left_out?: boolean;
}

export interface StatusPage {
  now_ms: number;
  total: number;
  updates: StatusUpdate[];
  /** What to send as `before` for the next page; null on the last one. */
  next: string | null;
}

/** Rows in a page, and the most the server gives in one. */
const PAGE = 10;
const MOST = 50;

export const HEALTH_WORD: Record<Health, string> = {
  on_track: 'On track',
  at_risk: 'At risk',
  off_track: 'Off track',
  complete: 'Complete',
};

const num = (id: string) => Number(id.slice(id.indexOf('-') + 1));

/** The page before `before`, or the newest `have` rows again (at least one page). */
export function getStatusUpdates(before: string | null, have = 0): Promise<StatusPage> {
  const limit = before ? PAGE : Math.min(MOST, Math.max(PAGE, have));
  return getJson<StatusPage>(`/status-updates?limit=${limit}${before ? `&before=${before}` : ''}`);
}

/** The drawn body of one update the list left undrawn: a page of that one alone, which the server draws. */
export async function getDrawn(id: string): Promise<Drawn | null> {
  const page = await getJson<StatusPage>(`/status-updates?limit=1&before=SU-${num(id) + 1}`);
  const u = page.updates[0];
  return u?.id === id ? (u.drawn ?? null) : null;
}

/**
 * `page` (the newest rows, or the ones after what is shown) put together with
 * the rows shown. A fresh newest page replaces every row it covers, so a
 * corrected or removed update does not linger; older rows already shown stay.
 */
export function merge(shown: StatusPage | null, page: StatusPage, older: boolean): StatusPage {
  if (!shown) return page;
  if (older) {
    const have = new Set(shown.updates.map((u) => u.id));
    return { ...page, updates: [...shown.updates, ...page.updates.filter((u) => !have.has(u.id))] };
  }
  const last = page.updates.at(-1);
  const tail = page.next && last ? shown.updates.filter((u) => num(u.id) < num(last.id)) : [];
  return { ...page, updates: [...page.updates, ...tail], next: tail.length ? shown.next : page.next };
}
