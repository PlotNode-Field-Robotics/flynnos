// The saved copies on this device that a signed-out person must not be able to
// read: the item index (Find) and the Codex articles kept for offline reading.
//
// A clear is owed from the moment it is asked for until both databases are
// known to be empty. That is written to localStorage before anything is
// cleared, so a tab closed half way finishes the job at the next start, and a
// clear that failed is said out loud instead of hidden. The same write is what
// tells the other open tabs (their `storage` event) that the session ended.

import { clearIndex } from './localIndex.svelte';
import { wipeMarks } from './markHook';
import { clearKept } from './offlineArticles';

const OWED = 'flynnos-clear-owed';
/** How long a start waits for an owed clear before it says it could not. */
const WAIT_MS = 5000;

export const deviceClear = $state({
  /** A clear was asked for and the copies could not be removed. */
  failed: false,
});

function owed(): string | null {
  try {
    return localStorage.getItem(OWED);
  } catch {
    return null;
  }
}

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
      open.onerror = () => resolve(none);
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
    } catch {
      resolve(false);
    }
  });
}

/** Clear both, check the disk, and only then drop the note that this was owed. */
async function run(mark: string | null): Promise<void> {
  // both empty what this page holds in memory before their first await
  await Promise.all([clearIndex(), clearKept()]);
  const left = await Promise.all([emptied('flynn-index', ['rows', 'meta']), emptied('flynn-offline-articles', ['articles'])]);
  const ok = left.every(Boolean);
  deviceClear.failed = !ok;
  // a note written since (another tab signing out) is that clear's to drop
  if (ok && owed() === mark) {
    try {
      localStorage.removeItem(OWED);
    } catch {
      // storage is off: nothing was noted
    }
  }
}

/** The session ended: note that a clear is owed, then do it. */
export function clearSignedOut(): Promise<void> {
  const mark = `${Date.now()}-${Math.random()}`;
  try {
    localStorage.setItem(OWED, mark);
  } catch {
    // storage is off: the clear still runs, it just cannot be resumed
  }
  return run(mark);
}

/**
 * At start: finish a clear an earlier page did not. It writes no new note, so
 * it tells the other tabs nothing: they may be signed in again.
 */
export async function finishOwedClear(): Promise<void> {
  const mark = owed();
  if (mark === null) return;
  wipeMarks(false);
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

/** Call `ended` when another tab of this browser signs out. Returns the removal. */
export function onOtherTabSignedOut(ended: () => void): () => void {
  const heard = (e: StorageEvent) => {
    if (e.key === OWED && e.newValue !== null) ended();
  };
  addEventListener('storage', heard);
  return () => removeEventListener('storage', heard);
}
