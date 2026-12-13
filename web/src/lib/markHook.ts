// The small part of marks (FT-716) the rest of the app may know without
// loading the marks code (lib/marks.svelte.ts comes with the GEM screen).
//
// - `markHook.ledger` is set while a GEM page is open: the change stream calls
//   it, and the marks are fetched again.
// - The device remembers in one flag whether it holds marks (unsent changes,
//   or the copy kept for reading with no connection), so the app can send them
//   or wipe them without loading the code when there is nothing to do.

export const markHook = { ledger: null as (() => void) | null };

const KEY = 'flynnos-marks';

/** `q`: unsent changes are kept; `c`: a copy of the marks is kept. */
export function flagged(): string {
  try {
    return localStorage.getItem(KEY) ?? '';
  } catch {
    return '';
  }
}

export function flag(bit: 'q' | 'c', on: boolean) {
  const have = flagged();
  const next = on ? (have.includes(bit) ? have : have + bit) : have.replace(bit, '');
  if (next === have) return;
  try {
    if (next === '') localStorage.removeItem(KEY);
    else localStorage.setItem(KEY, next);
  } catch {
    // it lasts for this page only
  }
}

/** Signed in: send what a device kept, even when the GEM screen is not open. */
export function sendKeptMarks() {
  if (flagged().includes('q')) void import('./marks.svelte').then((m) => m.startMarks());
}

/**
 * Wipe the marks this device keeps. Signing out on purpose: the unsent changes
 * too (as for captures, after the warning). The server ending the session:
 * only the copy, like the item index.
 */
export function wipeMarks(unsent: boolean) {
  const have = flagged();
  if (!have.includes('c') && !(unsent && have.includes('q'))) return;
  void import('./marks.svelte').then((m) => (unsent ? m.clearMarks() : m.clearMarkCopy()));
}
