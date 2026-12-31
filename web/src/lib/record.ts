// The plain layout of a record page (decision, status update, device, asset):
// which fields are facts to read, which are internals folded under Details,
// and the words for both. Any other kind keeps the ticket's field grid.
import type { ItemField, ItemPeer, ItemResponse } from './item';
import { codeWord, fieldLabel, isOwner } from './ticketEdit';

const RECORD_KINDS = new Set(['decision', 'status_update', 'device', 'asset']);

export const isRecord = (kind: string): boolean => RECORD_KINDS.has(kind);

/** What the record is kept by, not what it says. */
const INTERNAL = new Set([
  'session', 'from_session', 'accepted_by', 'file_pos', 'group_of', 'heading', 'import', 'import_key', 'import_hash',
  'external_id', 'external_ids', 'config_id', 'plugin', 'port', 'login', 'host_keys', 'screen_pin', 'digest',
  'confirmed_hash', 'card_hash', 'cursor', 'from_m', 'to_m', 'by_kind', 'confirm', 'review', 'handle',
]);

const LABEL: Record<string, string> = {
  decided_at: 'Decided',
  when_text: 'When',
  words: 'In your words',
  words_label: 'Confirmed by',
  reading: 'How it was read',
  goes_live: 'Takes effect',
  lifecycle: 'Condition',
  job: 'What it does',
  system: 'Runs',
  reach: 'Reached by',
  ha_entity: 'In Home Assistant',
  show_in_ha: 'Shown in Home Assistant',
  purchase_date: 'Bought',
  warranty_end: 'Warranty ends',
};

const WORD: Record<string, string> = {
  owner: 'You',
  owner_confirmed: 'You, with your passkey',
  relayed: 'An agent, relaying you',
  on_confirm: 'When confirmed',
  on_switch: 'At the switch-over',
};

/** Fields whose stored code reads as words even from a server that types them as text. */
const CODED = new Set(['status', 'state', 'health', 'lifecycle', 'goes_live', 'words_label', 'label', 'reach']);
/** These come first: where the record stands. */
const FIRST = ['status', 'state', 'health', 'lifecycle'];

export const recordLabel = (name: string): string => LABEL[name] ?? fieldLabel(name);

/** Is this field folded under Details? Internals, raw objects, and switches that are off. */
export function isInternal(f: ItemField): boolean {
  const v = f.value;
  if (INTERNAL.has(f.name) || /_(hash|id)$/.test(f.name) || v === false) return true;
  if (f.type === 'money') return false;
  const object = (x: unknown) => typeof x === 'object' && x !== null;
  return Array.isArray(v) ? v.some(object) : object(v);
}

export function splitRecord(fields: readonly ItemField[]): { facts: ItemField[]; details: ItemField[] } {
  const rank = (f: ItemField) => (FIRST.includes(f.name) ? FIRST.indexOf(f.name) : FIRST.length);
  return {
    facts: fields.filter((f) => !isInternal(f)).sort((a, b) => rank(a) - rank(b)),
    details: fields.filter(isInternal),
  };
}

const date = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium' });

/** Where a rule or procedure stands, and when it goes live, in plain words. */
export function ruleWords(kind: string | undefined, name: string, v: unknown): string | null {
  if (kind !== 'rule' && kind !== 'procedure') return null;
  if (name === 'state' && v === 'proposed') return 'Waits for your yes';
  if (name === 'goes_live' && v === 'on_confirm') return 'Live as soon as you confirm';
  if (name === 'goes_live' && v === 'on_switch') return 'At the switch-over';
  return null;
}

/** A rule has no title: its number and the start of its text. */
export function ruleHeading(item: { id: string; fields: ItemField[] }): string {
  const text = item.fields.find((f) => f.name === 'text')?.value;
  if (typeof text !== 'string' || !text.trim()) return item.id;
  const words = text.trim().replace(/\s+/g, ' ');
  if (words.length <= 60) return `${item.id} ${words}`;
  const cut = words.slice(0, 60);
  return `${item.id} ${cut.slice(0, cut.lastIndexOf(' ') > 30 ? cut.lastIndexOf(' ') : 60)}…`;
}

/** One stored value in plain words. */
export function plainWord(f: ItemField, v: unknown): string {
  if (typeof v === 'boolean') return v ? 'Yes' : 'No';
  if (typeof v === 'number' && f.type === 'date' && v > 1e11) return date.format(new Date(v));
  if (typeof v === 'string') {
    if (f.name === 'waiting_on' && isOwner(v)) return 'you';
    if (f.type === 'enum' || CODED.has(f.name)) return WORD[v] ?? codeWord(v);
    return v;
  }
  if (f.type === 'money' && typeof v === 'object' && v !== null && 'amount' in v && 'currency' in v) return `${String(v.amount)} ${String(v.currency)}`;
  return typeof v === 'number' ? String(v) : JSON.stringify(v);
}

/** The record this value names, when the page was told its title. */
export function peerOf(item: ItemResponse, v: unknown): (ItemPeer & { title: string }) | null {
  if (typeof v !== 'string') return null;
  const known = [item.parent, ...item.children, ...item.links].find((p) => p && p.id === v);
  return known?.title ? { id: v, kind: known.kind ?? '', title: known.title } : null;
}
