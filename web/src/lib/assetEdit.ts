// Editing an asset on its page (FT-2012). The form holds every plain field as
// text; a save is one update op with only what changed, pinned to the version
// the page read. The page is never sent a serial or a plate, so those two boxes
// start empty and an empty one changes nothing: typing replaces what is kept.

import { amountOf, asks } from './assets';
import type { ItemResponse } from './item';
import { tagsOf } from './ticketEdit';

/** The fields the form shows as they are stored. */
const PLAIN = ['name', 'type', 'lifecycle', 'make', 'model', 'purchase_date', 'warranty_end', 'tire_size', 'fuel', 'battery_profile', 'notes'] as const;
/** The fields that are kept hidden: written, never read back. */
export const HIDDEN = ['serial', 'plate'] as const;

export type AssetForm = Record<(typeof PLAIN)[number] | (typeof HIDDEN)[number] | 'price' | 'currency' | 'tags', string>;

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
  } as AssetForm;
  for (const f of PLAIN) form[f] = textOf(valueOf(item, f));
  return form;
}

/**
 * The update that takes the item from `before` to `after`, pinned to `v`;
 * null when nothing changed. An emptied field is unset (never the name).
 */
export function assetUpdate(id: string, v: string, before: AssetForm, after: AssetForm): Record<string, unknown> | null {
  const set: Record<string, unknown> = {};
  const unset: string[] = [];
  for (const f of [...PLAIN, ...HIDDEN]) {
    const now = f === 'notes' ? after[f] : after[f].trim();
    if (now === before[f] || !asks(f, after.type)) continue;
    if (now) set[f] = now;
    else if (f !== 'name') unset.push(f);
  }
  const amount = amountOf(after.price);
  if (after.price.trim() === '') {
    if (before.price) unset.push('price');
  } else if (amount && (amount !== before.price || after.currency.trim().toUpperCase() !== before.currency)) {
    set.price = { amount, currency: after.currency.trim().toUpperCase() };
  }
  const tags = tagsOf(after.tags);
  if (JSON.stringify(tags) !== JSON.stringify(tagsOf(before.tags))) {
    if (tags.length > 0) set.tags = tags;
    else unset.push('tags');
  }
  if (Object.keys(set).length === 0 && unset.length === 0) return null;
  return { op: 'update', id, expected_version: v, ...(Object.keys(set).length > 0 ? { set } : {}), ...(unset.length > 0 ? { unset } : {}) };
}
