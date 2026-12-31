// The saved copies on this device that a signed-out person must not be able to
// read: the item index (Find) and the Codex articles kept for offline reading.
// Signing out on purpose also drops what was never sent (captures, marks), and
// that is noted too, so it is finished like the rest. Saved views, with their
// search words, are kept (the owner's decision).
//
// A clear is owed from the moment it is asked for until both databases are
// known to be empty. That is written to localStorage before anything is
// cleared, so a tab closed half way finishes the job at the next start, and a
// clear that failed is said out loud instead of hidden. The same write is what
// tells the other open tabs (their `storage` event) that the session ended.

import { clearQueue } from './captureQueue.svelte';
import { clearIndex } from './localIndex.svelte';
import { wipeMarks } from './markHook';
import { clearKept } from './offlineArticles';

const OWED = 'flynnos-clear-owed';
/** Set beside it when the person signed out on purpose: the unsent things go too. */
const UNSENT = 'flynnos-clear-unsent';
/** Starts the note of a sign-out on purpose: another tab reads it from the event itself. */
const PURPOSE = 'purpose-';
/** How long a clear is waited for before it is said that it could not be done. */
const WAIT_MS = 5000;

export const deviceClear = $state({
  /** A clear was asked for and the copies could not be removed. */
  failed: false,
});

function read(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

function drop(key: string) {
  try {
    localStorage.removeItem(key);
  } catch {
    // storage is off: nothing was noted
  }
}

const owed = () => read(OWED);

/** The browser lets this page have no database at all, so nothing was ever saved. */
const noStorage = (e: unknown) => e instanceof DOMException && (e.name === 'SecurityError' || e.name === 'InvalidStateError');

/** True when these stores hold nothing (after one more try at clearing them). */
function emptied(name: string, stores: string[]): Promise<boolean> {
  return new Promise((resolve) => {
    if (typeof indexedDB === 'undefined') return resolve(true);
    try {
      let none = false;
      const open = indexedDB.open(name);
      // no such database: do not make one
      open.onupgradeneeded = () => {
        none = true;
        open.transaction?.abort();
      };
      open.onerror = () => resolve(none || noStorage(open.error));
      open.onblocked = () => resolve(false);
      open.onsuccess = () => {
        const d = open.result;
        const end = (ok: boolean) => {
          d.close();
          resolve(ok);
        };
        const there = stores.filter((s) => d.objectStoreNames.contains(s));
        if (there.length === 0) return end(true);
        try {
          const look = d.transaction(there, 'readonly');
          const counts = there.map((s) => look.objectStore(s).count());
          look.onabort = () => end(false);
          look.oncomplete = () => {
            if (counts.every((c) => c.result === 0)) return end(true);
            try {
              const tx = d.transaction(there, 'readwrite');
              tx.onabort = () => end(false);
              tx.oncomplete = () => end(true);
              for (const s of there) tx.objectStore(s).clear();
            } catch {
              end(false);
            }
          };
        } catch {
          end(false);
        }
      };
    } catch (e) {
      resolve(noStorage(e));
    }
  });
}

/** Clear, check the disk, and only then drop the note that this was owed. */
async function run(mark: string | null): Promise<void> {
  const unsent = read(UNSENT) !== null;
  // each empties what this page holds in memory before its first await
  const jobs: Promise<void>[] = [clearIndex(), clearKept()];
  if (unsent) {
    jobs.push(clearQueue());
    wipeMarks(true);
  }
  // one that fails is judged by what is left on the disk
  await Promise.allSettled(jobs);
  const checks = [emptied('flynn-index', ['rows', 'meta']), emptied('flynn-offline-articles', ['articles'])];
  if (unsent) checks.push(emptied('flynn-capture', ['queue']), emptied('flynn-marks', ['queue', 'copy']));
  const ok = (await Promise.all(checks)).every(Boolean);
  deviceClear.failed = !ok;
  // a note written since (another tab signing out) is that clear's to drop
  if (ok && owed() === mark) {
    drop(OWED);
    drop(UNSENT);
  }
}

/** Run a clear, but no longer than WAIT_MS: a disk that hangs is said too. */
async function capped(mark: string | null): Promise<void> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const late = new Promise<void>((resolve) => {
    timer = setTimeout(() => {
      deviceClear.failed = true;
      resolve();
    }, WAIT_MS);
  });
  await Promise.race([run(mark), late]);
  clearTimeout(timer);
}

/** The person is signing out on purpose. Call before the app learns it is signed out. */
export function noteSignOutOnPurpose() {
  try {
    localStorage.setItem(UNSENT, '1');
  } catch {
    // storage is off: the clear still runs, it just cannot be resumed
  }
}

/** The session ended: note that a clear is owed, then do it. */
export function clearSignedOut(): Promise<void> {
  // in the note too: this clear may be done, and UNSENT gone, before another tab hears of it
  const mark = `${read(UNSENT) === null ? '' : PURPOSE}${Date.now()}-${Math.random()}`;
  try {
    localStorage.setItem(OWED, mark);
  } catch {
    // storage is off: the clear still runs, it just cannot be resumed
  }
  return capped(mark);
}

/**
 * At start: finish a clear an earlier page did not. It writes no new note, so
 * it tells the other tabs nothing: they may be signed in again.
 */
export async function finishOwedClear(): Promise<void> {
  const mark = owed();
  if (mark === null) return;
  wipeMarks(false);
  await capped(mark);
}

/** Whether a clear is still noted as owed. */
export const clearIsOwed = () => owed() !== null;

/**
 * Someone is signed in: the copies start from nothing, and a note left by a
 * clear that failed goes once they are gone, so that a later tab does not wipe
 * the disk under this session. What is unsent from here on is this session's.
 */
export function clearForSignIn(): Promise<void> {
  drop(UNSENT);
  return capped(owed());
}

/**
 * Call `ended` when another tab of this browser signs out; `onPurpose` when the
 * person did it, rather than the session running out. Returns the removal.
 */
export function onOtherTabSignedOut(ended: (onPurpose: boolean) => void): () => void {
  const heard = (e: StorageEvent) => {
    if (e.key === OWED && e.newValue !== null) ended(e.newValue.startsWith(PURPOSE));
  };
  addEventListener('storage', heard);
  return () => removeEventListener('storage', heard);
}
