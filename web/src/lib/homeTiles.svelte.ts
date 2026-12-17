// The Home tiles' data: the last real answer from GET /api/v1/tiles and
// whether the next ask worked. Nothing is invented: before the first answer
// there is no data, and when asking fails the last answer stays, marked old.

import { getJson } from './api';
import type { TilesResponse } from './types';

/** How often Home asks while it is on screen. */
export const POLL_MS = 10_000;

export const tiles = $state({
  data: null as TilesResponse | null,
  /** Local time (ms) of the last answer that worked. */
  okAt: null as number | null,
  /** The last ask failed (offline, server down, not built). */
  failed: false,
  /** No answer yet. */
  loading: true,
  /** Local clock, moved on every ask, so "ago" texts stay honest. */
  now: Date.now(),
});

let inflight: AbortController | undefined;

export async function refreshTiles(): Promise<void> {
  inflight?.abort();
  const ac = new AbortController();
  inflight = ac;
  try {
    const d = await getJson<TilesResponse>('/tiles', ac.signal);
    if (ac.signal.aborted) return;
    tiles.data = d;
    tiles.okAt = Date.now();
    tiles.failed = false;
  } catch {
    if (ac.signal.aborted) return;
    tiles.failed = true;
  } finally {
    if (!ac.signal.aborted) {
      tiles.loading = false;
      tiles.now = Date.now();
    }
  }
}

/** Ask now and then every POLL_MS while the page is visible. Returns the stop. */
export function startTiles(): () => void {
  void refreshTiles();
  const timer = setInterval(() => {
    if (document.visibilityState === 'visible') void refreshTiles();
  }, POLL_MS);
  const onVisible = () => {
    if (document.visibilityState === 'visible') void refreshTiles();
  };
  document.addEventListener('visibilitychange', onVisible);
  addEventListener('online', onVisible);
  return () => {
    clearInterval(timer);
    document.removeEventListener('visibilitychange', onVisible);
    removeEventListener('online', onVisible);
    inflight?.abort();
  };
}

/** "just now", "3 min ago", "2 h ago", "4 d ago" from a number of seconds. */
export function ago(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds));
  if (s < 45) return 'just now';
  if (s < 90 * 60) return `${Math.max(1, Math.round(s / 60))} min ago`;
  if (s < 36 * 3600) return `${Math.round(s / 3600)} h ago`;
  return `${Math.round(s / 86400)} d ago`;
}

/** A number with at most one decimal; any other text as it is. */
export function showValue(state: string): string {
  if (/^-?\d+(\.\d+)?$/.test(state)) {
    return Number(state).toLocaleString(undefined, { maximumFractionDigits: 1 });
  }
  return state;
}
