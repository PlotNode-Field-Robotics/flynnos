// The asset list call (GET /api/v1/assets), its types (written by hand to
// match crates/flynnosd/src/portal_assets.rs) and how the list is filtered
// and sorted. Every word the kind takes comes from the server.

import { getJson } from './api';
import { codeWord, tagsOf } from './ticketEdit';

export interface AssetRow {
  id: string;
  name: string | null;
  type: string | null;
  lifecycle: string | null;
  /** unconfirmed, confirmed or ignored. */
  confirm: string | null;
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

/** A short hint under the type list, for the types whose name alone does not say. */
export const TYPE_HINTS: Record<string, string> = {
  power: 'Gear that charges, converts or feeds power: controller, inverter, UPS.',
  battery: 'A battery or pack itself.',
  generator: 'A fuel generator.',
  appliance: 'A machine in the house: fridge, washer, microwave.',
  home_system: 'Part of the house: well, septic, water heater, air conditioning.',
  property: 'Land or a building.',
  other: 'Use this when nothing else fits.',
};

/** The fields only some types take (crates/flynnos-assets/src/kinds.rs; the server refuses the rest). */
const TYPE_FIELDS: Record<string, readonly string[]> = {
  plate: ['vehicle', 'trailer'],
  tire_size: ['vehicle', 'trailer'],
  vin: ['vehicle', 'trailer'],
  fuel: ['vehicle'],
  battery_profile: ['power', 'battery'],
};

/** Is `field` asked for an asset of this type? */
export const asks = (field: string, type: string): boolean => TYPE_FIELDS[field]?.includes(type) ?? true;

/** The text fields of the add form, all as typed. */
export interface AssetDraft {
  name: string;
  type: string;
  /** A place id, `new` for one to be made, or '' for none. */
  place: string;
  newPlace: string;
  make: string;
  model: string;
  serial: string;
  purchase_date: string;
  warranty_end: string;
  price: string;
  currency: string;
  plate: string;
  tire_size: string;
  vin: string;
  fuel: string;
  battery_profile: string;
  tags: string;
  notes: string;
}

export const emptyDraft = (): AssetDraft => ({
  name: '', type: '', place: '', newPlace: '', make: '', model: '', serial: '', purchase_date: '', warranty_end: '',
  price: '', currency: 'USD', plate: '', tire_size: '', vin: '', fuel: '', battery_profile: '', tags: '', notes: '',
});

/** "1,234.5" or "$100" as the server's amount ("1234.50"); null when it is not one. */
export function amountOf(text: string): string | null {
  const m = /^\$?\s*(\d+)(?:\.(\d{1,2}))?$/.exec(text.replace(/,/g, '').trim());
  return m ? `${m[1]}.${(m[2] ?? '').padEnd(2, '0')}` : null;
}

/** The ops that make the asset the form describes, with its place; one change, all or nothing. */
export function addOps(d: AssetDraft): Record<string, unknown>[] {
  const fields: Record<string, unknown> = { name: d.name.trim() };
  const put = (name: keyof AssetDraft) => {
    const v = d[name].trim();
    if (v && asks(name, d.type)) fields[name] = v;
  };
  for (const f of ['type', 'make', 'model', 'serial', 'purchase_date', 'warranty_end', 'plate', 'tire_size', 'fuel', 'battery_profile', 'notes'] as const) put(f);
  if (d.vin.trim() && asks('vin', d.type)) fields.external_ids = { vin: d.vin.trim() };
  const amount = amountOf(d.price);
  if (amount) fields.price = { amount, currency: d.currency.trim().toUpperCase() };
  const tags = tagsOf(d.tags);
  if (tags.length > 0) fields.tags = tags;

  const ops: Record<string, unknown>[] = [];
  let place = d.place;
  if (place === 'new') {
    place = d.newPlace.trim() ? '$place' : '';
    if (place) ops.push({ op: 'create', kind: 'place', as: '$place', fields: { name: d.newPlace.trim() } });
  }
  ops.push({ op: 'create', kind: 'asset', as: '$asset', fields });
  if (place) ops.push({ op: 'locate', asset: '$asset', place });
  return ops;
}
