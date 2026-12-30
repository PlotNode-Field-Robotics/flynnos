// The words and rules of assets that the asset page and the Assets screen share.

import { codeWord } from './ticketEdit';

/** A type or lifecycle code as a word to read. */
export function assetWord(code: string): string {
  return code === 'tv' ? 'TV' : codeWord(code);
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

/** "1,234.5" or "$100" as the server's amount ("1234.50"); null when it is not one. */
export function amountOf(text: string): string | null {
  const m = /^\$?\s*(\d+)(?:\.(\d{1,2}))?$/.exec(text.replace(/,/g, '').trim());
  return m ? `${m[1]}.${(m[2] ?? '').padEnd(2, '0')}` : null;
}
