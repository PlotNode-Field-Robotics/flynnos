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

/** May an asset of this type keep `field`? One with no type yet may keep any. */
export const allows = (field: string, type: string): boolean => type === '' || asks(field, type);

/** How many decimals the server wants for a currency (0 for JPY, 3 for KWD). */
function decimalsOf(currency: string): number {
  try {
    return new Intl.NumberFormat('en', { style: 'currency', currency }).resolvedOptions().maximumFractionDigits ?? 2;
  } catch {
    return 2;
  }
}

/** "1,234.5" or "$100" as the server's amount ("1234.50"); null when it is not one in that currency. */
export function amountOf(text: string, currency = 'USD'): string | null {
  const m = /^\$?\s*(\d+)(?:\.(\d+))?$/.exec(text.replace(/,/g, '').trim());
  if (!m) return null;
  const places = decimalsOf(currency.trim().toUpperCase() || 'USD');
  const fraction = m[2] ?? '';
  if (fraction.length > places) return null;
  const whole = (m[1] ?? '0').replace(/^0+(?=\d)/, '');
  return places === 0 ? whole : `${whole}.${fraction.padEnd(places, '0')}`;
}

/** Who proposed something, where the writer's own name says little. */
export function writerWords(name: string): string {
  if (name === 'up') return 'the health check';
  if (name === 'ha-import') return 'the Home Assistant import';
  return name;
}

/** A meter as words: the health check writes `health` as `old -> new`. */
export function meterWords(name: string, value: string | number | null | undefined): { name: string; value: string } {
  const change = typeof value === 'string' ? /^(\S+) -> (\S+)$/.exec(value) : null;
  return {
    name: assetWord(name.replace(/-/g, '_')),
    value: change ? `${assetWord(change[2]!)} (was ${assetWord(change[1]!).toLowerCase()})` : value == null ? 'Not read yet' : String(value),
  };
}
