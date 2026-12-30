// Adding an asset (FT-2012): what the form holds and the ops it writes.

import { amountOf, asks } from './assets';
import { tagsOf } from './ticketEdit';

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

/** The ops that make the asset the form describes, with its place; one change, all or nothing. */
export function addOps(d: AssetDraft): Record<string, unknown>[] {
  const fields: Record<string, unknown> = { name: d.name.trim() };
  const put = (name: keyof AssetDraft) => {
    const v = d[name].trim();
    if (v && asks(name, d.type)) fields[name] = v;
  };
  for (const f of ['type', 'make', 'model', 'serial', 'purchase_date', 'warranty_end', 'plate', 'tire_size', 'fuel', 'battery_profile', 'notes'] as const) put(f);
  if (d.vin.trim() && asks('vin', d.type)) fields.external_ids = { vin: d.vin.trim() };
  const amount = amountOf(d.price, d.currency);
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
