// The help pages (GEM): GET /api/v1/gem lists them, GET /api/v1/gem/<kind>/<name>
// reads one. The server sends them from what it was built with; a name is only
// ever put in the address after it matched this shape.

import { ApiFailure, getJson } from './api';

export interface GemRow {
  kind: string;
  slug: string;
  id: string;
  summary: string;
  stub: boolean;
  /** kind/name of the bigger page this is a part of. */
  part_of?: string;
}

export interface GemList {
  count: number;
  pages: GemRow[];
}

export interface GemPage extends GemRow {
  body: string;
  /** The parts of this page that are about a thing of their own, in order. */
  sections?: { page: string; title: string }[];
  truncated: boolean;
}

const NAME = /^[A-Za-z0-9._-]{1,100}$/;

export function fetchGemList(signal?: AbortSignal): Promise<GemList> {
  return getJson<GemList>('/gem', signal);
}

export function fetchGemPage(kind: string, slug: string, signal?: AbortSignal): Promise<GemPage> {
  if (!NAME.test(kind) || !NAME.test(slug) || kind === '.' || kind === '..' || slug === '.' || slug === '..') {
    return Promise.reject(new ApiFailure(404, 'not_found'));
  }
  return getJson<GemPage>(`/gem/${kind}/${slug}`, signal);
}

/** A page with every word that was asked for. */
export interface GemHit {
  kind: string;
  slug: string;
  /** How good the match is; 0 is best. */
  rank: number;
  /** The text that matched, when it was not the name or the summary. */
  line?: string;
}

/** The longest text the server searches for. */
export const MAX_FIND = 100;

/** Looks inside every page. */
export async function searchGem(text: string, signal?: AbortSignal): Promise<GemHit[]> {
  return (await getJson<{ pages: GemHit[] }>(`/gem/search?q=${encodeURIComponent(text)}`, signal)).pages;
}

/** `kind/slug` from the address, or null when it is not that shape. */
export function parsePageParam(search: string): { kind: string; slug: string } | null {
  const p = new URLSearchParams(search).get('p');
  const m = p ? /^([A-Za-z0-9._-]{1,100})\/([A-Za-z0-9._-]{1,100})$/.exec(p) : null;
  return m ? { kind: m[1]!, slug: m[2]! } : null;
}

/** Rows whose kind, name or summary holds every word of the filter: what is known before the server answers. */
export function filterRows(rows: GemRow[], text: string): GemRow[] {
  const words = text.toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return rows;
  return rows.filter((r) => {
    const hay = `${r.kind} ${r.slug} ${r.summary}`.toLowerCase();
    return words.every((w) => hay.includes(w));
  });
}
