// The bytes of a stored file, for showing it in the page (FT-2010).
// What is shown, and how, is lib/looseKind.ts.

import { BUILD_HEADER, BUILD_ID } from './api';

export const looseHref = (hex: string): string => `/api/v1/owner/files/${encodeURIComponent(hex)}`;

export const loosePageHref = (hex: string, page: number): string => `${looseHref(hex)}?page=${page}&w=1200`;

async function get(url: string): Promise<Response> {
  const res = await fetch(url, { credentials: 'same-origin', cache: 'no-store', headers: { [BUILD_HEADER]: BUILD_ID } });
  if (!res.ok) throw new Error(`status ${res.status}`);
  return res;
}

/** The words of a file, from its download address (loose or attached). */
export async function fileText(url: string): Promise<string> {
  return (await get(url)).text();
}

/**
 * One page of a PDF, drawn by the server, and how many pages there are: one
 * request for both. It is put on a canvas, because an `<img>` of the same
 * address would ask again (the answer is not kept) and the page rules allow no
 * `blob:` address.
 */
export async function loosePage(hex: string, page: number): Promise<{ picture: ImageBitmap; pages: number }> {
  const res = await get(loosePageHref(hex, page));
  const pages = Number(res.headers.get('x-page-count'));
  if (!Number.isInteger(pages) || pages < 1) throw new Error('no page count');
  return { picture: await createImageBitmap(await res.blob()), pages };
}
