// The Home calls (/api/v1/home). The screen shows what these return and
// nothing else: no number on Home comes from anywhere but the server.

import { getJson, postJson } from './api';
import type { CaughtUpResponse, DigestResponse, HealthStrip } from './types';

/** A look-back, in hours (the server caps it at 30 days); null: from the mark. */
export type LookBack = { hours: number } | null;

export function getDigest(back: LookBack = null, signal?: AbortSignal): Promise<DigestResponse> {
  const q = back ? `?hours=${Math.max(1, Math.floor(back.hours))}` : '';
  return getJson<DigestResponse>(`/home/digest${q}`, signal);
}

/** Mark caught up at the `head` of the digest that was on screen. */
export function markCaughtUp(head: number): Promise<CaughtUpResponse> {
  return postJson<CaughtUpResponse>('/home/caught-up', { head });
}

export function getHealth(signal?: AbortSignal): Promise<HealthStrip> {
  return getJson<HealthStrip>('/home/health', signal);
}
