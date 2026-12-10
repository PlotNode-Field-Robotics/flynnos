// The item page's call (/api/v1/items/{id}), its types (written by hand to
// match crates/flynnosd/src/portal_item.rs) and the plain words it shows.

import { getJson, postJson } from './api';

/** Who made a change, and from what kind of source (F-065.2). */
export type Prov = 'flynn' | 'agent' | 'outside';

/** One field of an item page: the server only sends plain (not sensitive) fields. */
export interface ItemField {
  name: string;
  /** How to draw it: text, markdown, checklist, bool, number, enum, list, date, money, ref, object. */
  type: string;
  value: unknown;
  /**
   * Who last wrote this field, by the kind of source. `agent` is an AI guess
   * until Flynn writes the field himself. Absent or null: not known (tags never
   * carry one).
   */
  prov?: Prov | null;
}

/** A file attached to an item. The bytes are not in the answer. */
export interface ItemAttachment {
  lk: string;
  /** blob:sha256:<64 hex> */
  blob: string;
  filename: string | null;
  caption: string | null;
  /** Sniffed from the bytes by the server, never from the file name. */
  mime: string | null;
  size: number | null;
}

export interface ItemPeer {
  id: string;
  kind: string;
  title: string | null;
}

export interface ItemLink {
  ty: string;
  dir: 'out' | 'in';
  /** An item at the other end. */
  id?: string;
  kind?: string;
  title?: string | null;
  /** An end outside the store (a URL, a GitHub issue), as text. */
  ref?: string;
  external?: boolean;
}

export interface ItemHistoryEntry {
  seq: number;
  t: number;
  by: string;
  prov: Prov;
  what: string;
  fields: string[];
  why: string[];
}

/** GET /api/v1/items/{id} */
export interface ItemResponse {
  id: string;
  kind: string;
  v: string;
  title: string | null;
  created: number;
  updated: number;
  closed: { t: number; by: string } | null;
  provenance: { by: string; prov: Prov };
  fields: ItemField[];
  parent: ItemPeer | null;
  children: ItemPeer[];
  links: ItemLink[];
  attachments: ItemAttachment[];
  history: ItemHistoryEntry[];
}

export function getItem(id: string, signal?: AbortSignal): Promise<ItemResponse> {
  return getJson<ItemResponse>(`/items/${encodeURIComponent(id)}`, signal);
}

/** The tag that asks Claude to read an item's photos and PDFs. */
export const READ_ME_TAG = 'read-me';

/** A photo or a PDF: what Claude can read. */
export function readable(a: ItemAttachment): boolean {
  return a.mime !== null && (a.mime.startsWith('image/') || a.mime === 'application/pdf');
}

/** Does the item already carry the mark for Claude? */
export function isMarked(item: Pick<ItemResponse, 'fields'>): boolean {
  const tags = item.fields.find((f) => f.name === 'tags')?.value;
  return Array.isArray(tags) && tags.includes(READ_ME_TAG);
}

/** An AI guess: the field's last writer was an agent. */
export function isGuess(f: ItemField): boolean {
  return f.prov === 'agent';
}

/** POST /api/v1/items/{id}/read-me: mark a photo or PDF on the item for Claude. */
export function markForClaude(id: string, blob: string, key: string, signal?: AbortSignal) {
  return postJson<{ ok?: boolean }>(
    `/items/${encodeURIComponent(id)}/read-me`,
    { idempotency_key: key, blob },
    signal,
  );
}

/** The quiet "who made this" mark: a short word and what it means. */
export const PROV: Record<Prov, { word: string; means: string }> = {
  flynn: { word: 'Flynn', means: 'Written by Flynn' },
  agent: { word: 'Agent', means: 'Written by an agent: a guess until Flynn confirms it' },
  outside: { word: 'Outside', means: 'Came from an outside source (a connector or a service)' },
};

export const WHAT: Record<string, string> = {
  created: 'Created',
  changed: 'Changed',
  moved: 'Moved',
  tagged: 'Tags changed',
  closed: 'Closed',
  reopened: 'Reopened',
  kind_changed: 'Kind changed',
};

/** A field's value as plain text, whatever its type. Never HTML. */
export function fieldText(f: ItemField): string {
  const v = f.value;
  if (v === null || v === undefined) return '';
  if (typeof v === 'boolean') return v ? 'Yes' : 'No';
  if (typeof v === 'string' || typeof v === 'number') return String(v);
  if (f.type === 'money' && typeof v === 'object' && 'amount' in v && 'currency' in v) {
    return `${String(v.amount)} ${String(v.currency)}`;
  }
  if (Array.isArray(v)) {
    if (f.type === 'checklist') {
      return v
        .map((c: unknown) => {
          const o = c as { text?: unknown; done?: unknown };
          return `${o.done === true ? '[x]' : '[ ]'} ${String(o.text ?? '')}`;
        })
        .join('\n');
    }
    return v.map((x: unknown) => (typeof x === 'string' ? x : JSON.stringify(x))).join(', ');
  }
  return JSON.stringify(v);
}
