// The greeting is worked out in the browser from the device clock when the
// page runs, never when it is built: a build-time greeting would be the
// builder's hour, for ever (the prerender trap).

export type Part = 'morning' | 'afternoon' | 'evening';

/** 5:00 to 11:59 morning, 12:00 to 16:59 afternoon, the rest evening. */
export function partOfDay(d: Date): Part {
  const h = d.getHours();
  if (h >= 5 && h < 12) return 'morning';
  if (h >= 12 && h < 17) return 'afternoon';
  return 'evening';
}

export function greeting(d: Date): string {
  return `Good ${partOfDay(d)}, Flynn. Welcome back to the Grid`;
}

/** "just now", "5 minutes ago", "3 hours ago", "2 days ago" from a number of seconds. */
export function ago(seconds: number): string {
  const s = Math.max(0, Math.round(seconds));
  if (s < 45) return 'just now';
  const m = Math.round(s / 60);
  if (m < 60) return `${m} minute${m === 1 ? '' : 's'} ago`;
  const h = Math.round(m / 60);
  if (h < 48) return `${h} hour${h === 1 ? '' : 's'} ago`;
  const d = Math.round(h / 24);
  return `${d} day${d === 1 ? '' : 's'} ago`;
}
