// What the page can show of a file that is on no ticket or page (FT-2010), and
// its bytes. Nothing from a file is ever run or built into the page as HTML:
// words are drawn as text (or by the safe Markdown reader), a picture only as
// an <img>, a PDF only as the server's page pictures. So HTML and SVG files are
// read as words, and every other type is a download.

import { BUILD_HEADER, BUILD_ID } from './api';

export type ViewKind = 'picture' | 'pdf' | 'markdown' | 'text';

/** The biggest file read into the page as words, and as a picture. */
export const MAX_TEXT = 1024 * 1024;
export const MAX_PICTURE = 25 * 1024 * 1024;

const PICTURES = ['image/png', 'image/jpeg', 'image/gif', 'image/webp'];

/** How to show a file of this stored type, name and size; null: download only. */
export function viewKind(mime: string, name: string, size: number): ViewKind | null {
  const type = mime.split(';')[0]!.trim().toLowerCase();
  if (type === 'application/pdf') return 'pdf';
  if (PICTURES.includes(type)) return size <= MAX_PICTURE ? 'picture' : null;
  if (!(type.startsWith('text/') || type === 'application/json' || type === 'image/svg+xml' || type === 'application/xml')) return null;
  if (size > MAX_TEXT) return null;
  return /\.(md|markdown)$/i.test(name) ? 'markdown' : 'text';
}

export const looseHref = (hex: string): string => `/api/v1/owner/files/${encodeURIComponent(hex)}`;

export const loosePageHref = (hex: string, page: number): string => `${looseHref(hex)}?page=${page}&w=1200`;

async function get(url: string): Promise<Response> {
  const res = await fetch(url, { credentials: 'same-origin', cache: 'no-store', headers: { [BUILD_HEADER]: BUILD_ID } });
  if (!res.ok) throw new Error(`status ${res.status}`);
  return res;
}

export async function looseText(hex: string): Promise<string> {
  return (await get(looseHref(hex))).text();
}

/** How many pages the PDF has, by drawing its first one. */
export async function loosePages(hex: string): Promise<number> {
  const n = Number((await get(loosePageHref(hex, 1))).headers.get('x-page-count'));
  if (!Number.isInteger(n) || n < 1) throw new Error('no page count');
  return n;
}
