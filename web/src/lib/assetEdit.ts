// Editing an asset on its page (FT-2012). The form holds every plain field as
// text; a save is one update op with only what changed, pinned to the version
// the page read. The page is never sent a serial, plate or VIN, so those boxes
// start empty and an empty one changes nothing: typing replaces what is kept.

import { allows, amountOf } from './assets';
import type { ItemResponse } from './item';
import { tagsOf } from './ticketEdit';

/** The fields the form shows as they are stored. */
const PLAIN = ['name', 'type', 'lifecycle', 'make', 'model', 'purchase_date', 'warranty_end', 'tire_size', 'fuel', 'battery_profile', 'notes'] as const;
/** The fields that are kept hidden: written, never read back. */
export const HIDDEN = ['serial', 'plate'] as const;

export type AssetForm = Record<(typeof PLAIN)[number] | (typeof HIDDEN)[number] | 'vin' | 'price' | 'currency' | 'tags', string>;

const valueOf = (item: ItemResponse, name: string): unknown => item.fields.find((f) => f.name === name)?.value;
const textOf = (v: unknown): string => (typeof v === 'string' ? v : '');

/** The form as the item is now. */
export function formOf(item: ItemResponse): AssetForm {
  const price = valueOf(item, 'price') as { amount?: unknown; currency?: unknown } | undefined;
  const tags = valueOf(item, 'tags');
  const form = {
    price: textOf(price?.amount),
    currency: textOf(price?.currency) || 'USD',
    tags: Array.isArray(tags) ? tags.join(', ') : '',
    serial: '',
    plate: '',
    vin: '',
  } as AssetForm;
  for (const f of PLAIN) form[f] = textOf(valueOf(item, f));
  return form;
}

/** What each box is called, for a message about it. */
const LABELS: Record<keyof AssetForm, string> = {
  name: 'Name',
  type: 'Type',
  lifecycle: 'Lifecycle',
  make: 'Make',
  model: 'Model',
  serial: 'Serial number',
  plate: 'Licence plate',
  vin: 'VIN',
  tire_size: 'Tire size',
  fuel: 'Fuel',
  battery_profile: 'Battery profile',
  purchase_date: 'Bought on',
  warranty_end: 'Warranty ends',
  price: 'Price',
  currency: 'Currency',
  tags: 'Tags',
  notes: 'Notes',
};

/**
 * The open form moved onto a newer copy of the item: a box that was not touched
 * takes the new value, a touched one keeps what was typed. `both` names the
 * boxes changed on both sides, which the next save would write over.
 */
export function rebase(form: AssetForm, opened: AssetForm, now: AssetForm): { form: AssetForm; both: string[] } {
  const out = { ...form };
  const both: string[] = [];
  for (const k of Object.keys(LABELS) as (keyof AssetForm)[]) {
    if (form[k] === opened[k]) out[k] = now[k];
    else if (now[k] !== opened[k] && now[k] !== form[k]) both.push(LABELS[k]);
  }
  return { form: out, both };
}

/** The hidden boxes and type-bound fields a change of type takes away, by name. */
export function dropped(before: AssetForm, after: AssetForm): string[] {
  if (before.type === after.type) return [];
  return (['plate', 'tire_size', 'fuel', 'battery_profile'] as const)
    .filter((f) => allows(f, before.type) && !allows(f, after.type) && (f === 'plate' || before[f] !== ''))
    .map((f) => (f === 'plate' ? 'any stored licence plate' : LABELS[f].toLowerCase()));
}

/**
 * The update that takes the item from `before` to `after`, pinned to `v`;
 * null when nothing changed. An emptied field is unset (never the name).
 * `unset` names are sent in alphabetical order, so the same edit is always the
 * same op, whatever order the form's fields are walked in.
 */
export function assetUpdate(id: string, v: string, before: AssetForm, after: AssetForm): Record<string, unknown> | null {
  const set: Record<string, unknown> = {};
  const unset: string[] = [];
  for (const f of [...PLAIN, ...HIDDEN]) {
    const now = f === 'notes' ? after[f] : after[f].trim();
    if (!allows(f, after.type)) {
      // the new type does not take it: it goes in the same write, or the server
      // refuses the whole save. A plate is never read, so it is unset unseen.
      if (before.type !== after.type && allows(f, before.type) && (f === 'plate' || before[f] !== '')) unset.push(f);
      continue;
    }
    if (now === before[f]) continue;
    if (now) set[f] = now;
    else if (f !== 'name') unset.push(f);
  }
  // the VIN is one of the ids kept for other systems; the server keeps the rest
  const vin = after.vin.trim();
  if (vin && vin !== before.vin && allows('vin', after.type)) set.external_ids = { vin };
  const currency = after.currency.trim().toUpperCase();
  if (after.price.trim() === '') {
    if (before.price) unset.push('price');
  } else if (after.price !== before.price || currency !== before.currency) {
    // only when touched: a stored price is never rewritten by a save of something else
    const amount = amountOf(after.price, currency);
    if (amount) set.price = { amount, currency };
  }
  const tags = tagsOf(after.tags);
  if (JSON.stringify(tags) !== JSON.stringify(tagsOf(before.tags))) {
    if (tags.length > 0) set.tags = tags;
    else unset.push('tags');
  }
  unset.sort();
  if (Object.keys(set).length === 0 && unset.length === 0) return null;
  return { op: 'update', id, expected_version: v, ...(Object.keys(set).length > 0 ? { set } : {}), ...(unset.length > 0 ? { unset } : {}) };
}
