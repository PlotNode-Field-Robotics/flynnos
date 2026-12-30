// The days of the waiting list (FT-2022). Pure code.

/** The longest "Not now": after it the item is asked again (the bell stays truthful). */
export const MAX_PUT_OFF_DAYS = 30;

/** The local day `days` from now, as a date field holds it. */
export function dayIn(days: number, now: Date = new Date()): string {
  const d = new Date(now.getFullYear(), now.getMonth(), now.getDate() + days);
  const two = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}`;
}

/** How long it has waited, in whole days or hours. */
export function waited(since: number, now: number = Date.now()): string {
  const hours = Math.floor(Math.max(0, now - since) / 3_600_000);
  if (hours < 1) return 'waiting under an hour';
  if (hours < 24) return hours === 1 ? 'waiting 1 hour' : `waiting ${hours} hours`;
  const days = Math.floor(hours / 24);
  return days === 1 ? 'waiting 1 day' : `waiting ${days} days`;
}
