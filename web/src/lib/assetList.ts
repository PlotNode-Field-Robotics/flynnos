// The asset list call (GET /api/v1/assets), its types (written by hand to
// match crates/flynnosd/src/portal_assets.rs) and how the list is filtered
// and sorted. Every word the kind takes comes from the server.

import { getJson } from './api';
import { codeWord } from './ticketEdit';

export interface AssetRow {
  id: string;
  name: string | null;
  type: string | null;
  lifecycle: string | null;
  /** unconfirmed, confirmed or ignored. */
  confirm: string | null;
  /** It waits for the owner's confirm. */
  waiting?: boolean;
  /** Which of serial, plate and vin are not yet checked. */
  unchecked?: string[];
  /** The version this row was read at. */
  v?: string;
  make: string | null;
  model: string | null;
  tags: string[];
  /** A place id (`PL-2`), when the asset is somewhere. */
  place: string | null;
  /** The hash of its first picture. */
  picture: string | null;
  updated: number;
}

export interface Place {
  id: string;
  name: string | null;
  type: string | null;
  parent: string | null;
}

export interface AssetsResponse {
  /** How many assets there are; `assets` may hold fewer. */
  total: number;
  assets: AssetRow[];
  places: Place[];
  types: string[];
  lifecycles: string[];
  place_types: string[];
}

export function getAssets(signal?: AbortSignal): Promise<AssetsResponse> {
  return getJson<AssetsResponse>('/assets', signal);
}

/** A type or lifecycle code as a word to read. */
export function assetWord(code: string): string {
  return code === 'tv' ? 'TV' : codeWord(code);
}

/** "Shed / Top shelf": a place with the places it is inside. */
export function placeName(places: readonly Place[], id: string): string {
  const parts: string[] = [];
  let at: string | null = id;
  // a short walk: places nest a few deep, and a broken chain never loops
  for (let i = 0; at && i < 8; i++) {
    const p: Place | undefined = places.find((x) => x.id === at);
    parts.unshift(p?.name ?? at);
    at = p?.parent ?? null;
  }
  return parts.join(' / ');
}

export type AssetSort = 'name' | 'updated' | 'type' | 'place';

export interface AssetFilter {
  words: string;
  type: string;
  lifecycle: string;
  place: string;
  /** '' is everything but the ignored ones. */
  confirm: string;
  sort: AssetSort;
}

export const NO_FILTER: AssetFilter = { words: '', type: '', lifecycle: '', place: '', confirm: '', sort: 'name' };

/** Is `id` the place `wanted`, or somewhere inside it? */
function within(places: readonly Place[], id: string | null, wanted: string): boolean {
  let at = id;
  for (let i = 0; at && i < 8; i++) {
    if (at === wanted) return true;
    at = places.find((x) => x.id === at)?.parent ?? null;
  }
  return false;
}

/** The rows to show, in order. Every word typed must be somewhere in the row. */
export function shownAssets(data: AssetsResponse, f: AssetFilter): AssetRow[] {
  const words = f.words.toLowerCase().split(/\s+/).filter(Boolean);
  const place = (a: AssetRow) => (a.place ? placeName(data.places, a.place) : '');
  const rows = data.assets.filter((a) => {
    if (f.type && a.type !== f.type) return false;
    if (f.lifecycle && a.lifecycle !== f.lifecycle) return false;
    if (f.place && !within(data.places, a.place, f.place)) return false;
    if (f.confirm ? a.confirm !== f.confirm : a.confirm === 'ignored') return false;
    const text = [a.id, a.name, a.make, a.model, a.type && assetWord(a.type), place(a), ...a.tags].join(' ').toLowerCase();
    return words.every((w) => text.includes(w));
  });
  const by = (a: string, b: string) => a.localeCompare(b, undefined, { sensitivity: 'base', numeric: true });
  // rows with nothing to sort on go last
  const last = (a: string, b: string) => (a === b ? 0 : !a ? 1 : !b ? -1 : by(a, b));
  const name = (a: AssetRow) => a.name ?? a.id;
  return rows.sort((a, b) => {
    if (f.sort === 'updated') return b.updated - a.updated;
    if (f.sort === 'type') return last(a.type ?? '', b.type ?? '') || by(name(a), name(b));
    if (f.sort === 'place') return last(place(a), place(b)) || by(name(a), name(b));
    return by(name(a), name(b));
  });
}
