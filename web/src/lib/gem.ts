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
}

export interface GemList {
  count: number;
  pages: GemRow[];
}

export interface GemPage extends GemRow {
  body: string;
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

/** `kind/slug` from the address, or null when it is not that shape. */
export function parsePageParam(search: string): { kind: string; slug: string } | null {
  const p = new URLSearchParams(search).get('p');
  const m = p ? /^([A-Za-z0-9._-]{1,100})\/([A-Za-z0-9._-]{1,100})$/.exec(p) : null;
  return m ? { kind: m[1]!, slug: m[2]! } : null;
}

/** Rows whose kind, name or summary holds every word of the filter. */
export function filterRows(rows: GemRow[], text: string): GemRow[] {
  const words = text.toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return rows;
  return rows.filter((r) => {
    const hay = `${r.kind} ${r.slug} ${r.summary}`.toLowerCase();
    return words.every((w) => hay.includes(w));
  });
}

/** Rows grouped by kind, kinds and rows in name order. */
export function groupByKind(rows: GemRow[]): { kind: string; rows: GemRow[] }[] {
  const by = new Map<string, GemRow[]>();
  for (const r of rows) by.set(r.kind, [...(by.get(r.kind) ?? []), r]);
  return [...by.entries()]
    .sort((a, b) => a[0].localeCompare(b[0]))
    .map(([kind, rs]) => ({ kind, rows: rs.sort((a, b) => a.slug.localeCompare(b.slug)) }));
}
