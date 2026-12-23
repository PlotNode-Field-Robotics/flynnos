// The home time zone (FT-1781): days (due dates, "today", the timeline) are
// counted where the home is, not where this phone or laptop happens to be.
// The server says it with the sign-in check; the last answer is kept on the
// device for offline. Until one has come, the device's own zone is used.
// No runes here: a spec imports day() (lib/find.ts) in plain Node.

import { createSubscriber } from 'svelte/reactivity';

const KEY = 'flynnos.zone';

function formatter(timeZone: string | undefined): Intl.DateTimeFormat | null {
  try {
    return new Intl.DateTimeFormat('en-US', { timeZone, year: 'numeric', month: '2-digit', day: '2-digit' });
  } catch {
    return null; // not a zone this browser knows
  }
}

function kept(): Intl.DateTimeFormat | null {
  try {
    const name = localStorage.getItem(KEY);
    return name ? formatter(name) : null;
  } catch {
    return null;
  }
}

let home = kept();
let device: Intl.DateTimeFormat | null = null;

// what reads a day draws it again when the zone arrives
let changed = () => {};
const watch = createSubscriber((update) => {
  changed = update;
  return () => (changed = () => {});
});

export function setHomeZone(name: unknown) {
  if (typeof name !== 'string' || !name) return;
  const f = formatter(name);
  if (!f) return;
  home = f;
  changed();
  try {
    localStorage.setItem(KEY, name);
  } catch {
    // storage is off: known for this page only
  }
}

/** Signed out: where the home is leaves this device. */
export function clearHomeZone() {
  home = null;
  changed();
  try {
    localStorage.removeItem(KEY);
  } catch {
    // storage is off: nothing was kept
  }
}

/** `2026-12-09`: the day it is at `ms` in the home zone. */
export function homeDay(ms: number): string {
  watch();
  const parts = (home ?? (device ??= formatter(undefined)!)).formatToParts(ms);
  const of = (t: string) => parts.find((p) => p.type === t)?.value ?? '';
  return `${of('year')}-${of('month')}-${of('day')}`;
}
