// The Codex reader's pictures (C1, FT-1028): which attached files are
// pictures, their addresses (the original and the two size variants the
// server makes, /api/v1/blob/<hex>?w=400|1200), and the list the lightbox
// walks. Nothing here is drawn; it only reads what the server sent (RL-16).
import type { Figure } from './markdown';
import { blobHref, type ArticleFile } from './item';

/** The media types the browser is allowed to show in place (the server's own list). */
const PICTURE = new Set(['image/png', 'image/jpeg', 'image/gif', 'image/webp']);

/** The widths the server makes a picture at. */
export type Width = 400 | 1200;

/** The 64 hex digits of a `blob:sha256:<hex>` reference, or null. */
export function hexOf(blob: string): string | null {
  const m = /^(?:blob:)?(?:sha256:)?([0-9a-f]{64})$/.exec(blob);
  return m ? (m[1] ?? null) : null;
}

/** Is this attached file a picture the page can draw? */
export function isPicture(f: Pick<ArticleFile, 'mime'>): boolean {
  return PICTURE.has(f.mime.split(';')[0]?.trim().toLowerCase() ?? '');
}

/** The original file's address. */
export function originalHref(hex: string): string {
  return blobHref(hex);
}

/** A size variant's address (the server answers 503 when it has none; the page then uses the original). */
export function variantHref(hex: string, w: Width): string {
  return `${blobHref(hex)}?w=${w}`;
}

/** One picture on the page: an attached file, with the caption the page gives it. */
export interface Pic {
  /** The attachment's file name (the key: the same name again is a newer version). */
  name: string;
  hex: string;
  file: ArticleFile;
  /** The caption: from the text that shows it, else the attachment's own, else none. */
  caption: string | null;
}

/** A file name as it is looked up: case and surrounding space do not matter. */
const key = (n: string) => n.trim().toLowerCase();

/** The article's files by name (the newest version of each; the server groups them). */
export function filesByName(files: readonly ArticleFile[]): Map<string, ArticleFile> {
  const m = new Map<string, ArticleFile>();
  for (const f of files) m.set(key(f.name), f);
  return m;
}

/** The attached file a picture line names, if it is an attached picture. */
export function findPicture(byName: Map<string, ArticleFile>, name: string): ArticleFile | null {
  const f = byName.get(key(name));
  return f && !f.forgotten && isPicture(f) && hexOf(f.blob) ? f : null;
}

/**
 * Every picture on the page, in reading order, each once: the hero first (the
 * chosen cover, else the first picture attached), then
 * the pictures the text shows (figures and galleries, in order), then the
 * attached pictures the text does not show (in the order they were attached).
 */
export function pagePictures(
  files: readonly ArticleFile[],
  figures: readonly Figure[],
  attachOrder: readonly string[],
  cover?: string | null,
): { hero: Pic | null; all: Pic[] } {
  const byName = filesByName(files);
  const seen = new Set<string>();
  const all: Pic[] = [];
  const captions = new Map<string, string>();
  for (const f of figures) if (f.caption && !captions.has(key(f.file))) captions.set(key(f.file), f.caption);
  const add = (file: ArticleFile) => {
    const k = key(file.name);
    const hex = hexOf(file.blob);
    if (seen.has(k) || !hex || file.forgotten || !isPicture(file)) return;
    seen.add(k);
    all.push({ name: file.name, hex, file, caption: captions.get(k) ?? file.caption ?? null });
  };
  // the attached pictures, in the order they were attached (the server lists files by name)
  const rank = new Map<string, number>();
  attachOrder.forEach((n, i) => {
    if (!rank.has(key(n))) rank.set(key(n), i);
  });
  const attached = files
    .filter((f) => isPicture(f) && !f.forgotten)
    .map((f, i) => ({ f, r: rank.get(key(f.name)) ?? attachOrder.length + i }))
    .sort((a, b) => a.r - b.r)
    .map((x) => x.f);
  // the hero: the chosen cover when it is still an attached picture, else the first one
  const heroFile = attached.find((f) => key(f.name) === key(cover ?? '')) ?? attached[0] ?? null;
  if (heroFile) add(heroFile);
  for (const f of figures) {
    const file = findPicture(byName, f.file);
    if (file) add(file);
  }
  for (const f of attached) add(f);
  return { hero: all[0] ?? null, all };
}

/** How the article reader finds and opens the pictures its text names (Markdown.svelte). */
export interface Pictures {
  /** The attached picture with this file name (newest version), or null when none is attached. */
  find: (file: string) => { hex: string; name: string } | null;
  /** Open the lightbox at this file. */
  open: (file: string) => void;
}
