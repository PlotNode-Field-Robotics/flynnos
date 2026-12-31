// The days of the waiting list (FT-2022). Pure code.

import { homeDay } from './zone';

/** The longest "Not now": after it the item is asked again (the bell stays truthful). */
export const MAX_PUT_OFF_DAYS = 30;

/**
 * The day `days` from today, as a date field holds it. Today is the day in the
 * home zone, which is what the server compares a `start` with.
 */
export function dayIn(days: number, now: Date = new Date()): string {
  const [y = 0, m = 1, d = 1] = homeDay(now.getTime()).split('-').map(Number);
  return new Date(Date.UTC(y, m - 1, d + days)).toISOString().slice(0, 10);
}

/** How long it has waited, in whole days or hours. */
export function waited(since: number, now: number = Date.now()): string {
  const hours = Math.floor(Math.max(0, now - since) / 3_600_000);
  if (hours < 1) return 'waiting under an hour';
  if (hours < 24) return hours === 1 ? 'waiting 1 hour' : `waiting ${hours} hours`;
  const days = Math.floor(hours / 24);
  return days === 1 ? 'waiting 1 day' : `waiting ${days} days`;
}
