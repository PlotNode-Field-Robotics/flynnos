// The bytes of a file that is on no ticket or page, for showing it (FT-2010).
// What is shown, and how, is lib/looseKind.ts.

import { BUILD_HEADER, BUILD_ID } from './api';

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
