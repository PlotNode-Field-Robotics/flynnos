// The status updates (GET /api/v1/status-updates, FT-677): short dated notes
// of what was done since the last one, newest first, the whole log a page at
// a time. Claude writes them over the MCP; the Portal reads them.

import { getJson } from './api';

export type Health = 'on_track' | 'at_risk' | 'off_track' | 'complete';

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
