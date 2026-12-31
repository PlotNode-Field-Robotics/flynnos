// The "Now" board call (/api/v1/now) and the plain words for a wait. The
// screen shows what the server returns and nothing else: whether a row is red
// is the server's word, never worked out here.

import { getJson } from './api';
import { ago } from './greeting';

/** What a piece of work is waiting for. `met` is null when nobody can tell. */
export interface NowWait {
  on: string;
  ref: string | null;
  then: string | null;
  since_ms: number | null;
  met: boolean | null;
}

/** One session and what it is on. */
export interface NowRow {
  session?: string | null;
  work?: string | null;
  item?: string | null;
  title?: string | null;
  role?: string | null;
  model?: string | null;
  state?: string | null;
  wait?: NowWait | null;
  red?: boolean | null;
  last_write_ms?: number | null;
  holds?: string[];
}

/** One thing that waits for the person, and how much answering it frees. */
export interface NowAsk {
  item: string;
  title: string;
  frees?: number | null;
}

/** GET /api/v1/now (crates/flynnos-portal-api, now.rs; data from flynnosd's portal_now.rs). */
export interface NowResponse {
  waiting_on_you: { count: number; frees: number; rows: NowAsk[] };
  rows: NowRow[];
  at_ms: number;
}

export function getNow(signal?: AbortSignal): Promise<NowResponse> {
  return getJson<NowResponse>('/now', signal);
}

const WAITS: Record<string, string> = {
  flynn: 'Waiting on you',
  item: 'Waiting on another ticket',
  ci: 'Waiting on tests',
  review: 'Waiting on a review',
  merge: 'Waiting on a merge',
  live: 'Waiting to go live',
  job: 'Waiting on a device job',
  returned: 'Waiting on a helper',
  time: 'Waiting for a set time',
  other: 'Waiting on something else',
};

/** The one line a row says about why it is or is not moving. */
export function waitWords(r: NowRow, now: number): string {
  const w = r.wait;
  if (!w) return r.red ? stuckWords(r, now) : 'Not waiting';
  const what = WAITS[w.on] ?? 'Waiting';
  const named = w.ref ? `${what} (${w.ref})` : what;
  return w.met === true ? `${named}: that is done, ready to go on` : named;
}

/** A stuck row that waits on nothing: only what the server knows of it. */
function stuckWords(r: NowRow, now: number): string {
  if (r.last_write_ms) {
    const long = ago((now - r.last_write_ms) / 1000).replace(/ ago$/, '');
    if (long !== 'just now') return `No news for ${long}`;
  }
  return r.session ? 'Nothing says what it is waiting for' : 'Marked in progress, and no session holds it';
}

export const tickets = (n: number) => `${n} ticket${n === 1 ? '' : 's'}`;
