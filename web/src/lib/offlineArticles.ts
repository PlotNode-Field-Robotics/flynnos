// Offline reading (Codex C8, FT-1035): this device keeps the last 20 Codex
// articles Flynn opened, so the phone can read them with no network and no
// session.
//
// What it keeps and what it never does:
//   - only Codex article pages (the article part of an item, its title, who
//     wrote it and when); never tickets, notes, the index or any other
//     Portal data, and never the files' bytes (pictures say they are missing)
//   - read-only: the copy drops the review state and the rollback floor, and
//     the offline page draws the article with no version, so it offers no
//     "I've read it", no edit, no photo and no rollback: nothing is written
//   - the server saying "signed out" (a sign-out, a 401) wipes it (App.svelte),
//     and so does a new sign-in, so a copy never carries over to another
//     session
//   - the 20 most recently opened stay; opening one again moves it to the top
import type { ArticleView, Prov } from './item';

export const KEEP = 20;

export interface KeptArticle {
  id: string;
  title: string;
  provenance: { by: string; prov: Prov };
  updated: number;
  /** When this device last opened it (ms). */
  kept: number;
  article: ArticleView;
}

const DB = 'flynn-offline-articles';
const STORE = 'articles';

let dbp: Promise<IDBDatabase | null> | null = null;

function db(): Promise<IDBDatabase | null> {
  dbp ??= new Promise((resolve) => {
    if (typeof indexedDB === 'undefined') return resolve(null);
    try {
      const open = indexedDB.open(DB, 1);
      open.onupgradeneeded = () => {
        open.result.createObjectStore(STORE, { keyPath: 'id' });
      };
      open.onsuccess = () => {
        open.result.onversionchange = () => {
          open.result.close();
          dbp = null;
        };
        resolve(open.result);
      };
      // no database this time: try again on the next call, not never
      open.onerror = () => {
        dbp = null;
        resolve(null);
      };
      open.onblocked = () => {
        dbp = null;
        resolve(null);
      };
    } catch {
      dbp = null;
      resolve(null);
    }
  });
  return dbp;
}

function done(tx: IDBTransaction): Promise<boolean> {
  return new Promise((resolve) => {
    tx.oncomplete = () => resolve(true);
    tx.onerror = () => resolve(false);
    tx.onabort = () => resolve(false);
  });
}

/** Bumped by clearKept: a save that started before a sign-out puts nothing back. */
let generation = 0;

/** Read before a fetch starts and pass to keepArticle: an answer in flight across a wipe is not kept. */
export function keptGeneration(): number {
  return generation;
}

/** A Codex article: the only kind of item this keeps. */
export function isCodexArticle(id: string, kind: string): boolean {
  return kind === 'article' && /^CDX-\d+$/.test(id);
}

/** Keep (or move to the top) one opened article; drop the oldest past KEEP. Best effort. */
export async function keepArticle(a: Omit<KeptArticle, 'kept'>, gen = generation, now = Date.now()): Promise<void> {
  const d = await db();
  if (!d || gen !== generation) return;
  // the read-only copy: no review bar, no rollback
  const article: ArticleView = { ...a.article, review: undefined, rollback_floor: undefined } as ArticleView;
  const row: KeptArticle = { id: a.id, title: a.title, provenance: a.provenance, updated: a.updated, kept: now, article };
  try {
    const tx = d.transaction(STORE, 'readwrite');
    const s = tx.objectStore(STORE);
    s.put(row);
    const all = s.getAll();
    all.onsuccess = () => {
      const rows = (all.result as KeptArticle[]).sort((x, y) => y.kept - x.kept);
      for (const old of rows.slice(KEEP)) s.delete(old.id);
    };
    await done(tx);
  } catch {
    // quota or a closed database: reading offline is a convenience
  }
}

/** The kept articles, newest opened first. */
export async function listKept(): Promise<KeptArticle[]> {
  const d = await db();
  if (!d) return [];
  try {
    const tx = d.transaction(STORE, 'readonly');
    const req = tx.objectStore(STORE).getAll();
    const ok = await done(tx);
    if (!ok) return [];
    return (req.result as KeptArticle[]).sort((x, y) => y.kept - x.kept).slice(0, KEEP);
  } catch {
    return [];
  }
}

/** Forget every kept article (sign-out, a 401, a new sign-in). */
export async function clearKept(): Promise<void> {
  generation++;
  const d = await db();
  if (!d) return;
  try {
    const tx = d.transaction(STORE, 'readwrite');
    tx.objectStore(STORE).clear();
    await done(tx);
  } catch {
    // nothing to clear
  }
}
