// The item page's call (/api/v1/items/{id}), its types (written by hand to
// match crates/flynnosd/src/portal_item.rs) and the plain words it shows.

import { getJson } from './api';

/** Who made a change, and from what kind of source (F-065.2). */
export type Prov = 'flynn' | 'agent' | 'outside';

/** One field of an item page: the server only sends plain (not sensitive) fields. */
export interface ItemField {
  name: string;
  /** How to draw it: text, markdown, checklist, bool, number, enum, list, date, money, ref, object. */
  type: string;
  value: unknown;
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

/** One attached file (the bytes come from GET /api/v1/blob/{hash}). */
export interface ItemAttachment {
  link: string;
  /** 64 lowercase hex digits. */
  hash: string;
  filename: string;
  caption: string | null;
  size: number;
  mime: string;
  /** The server shows this type in the browser (image, PDF, plain text); anything else is saved. */
  inline: boolean;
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

/** The four marks a Codex claim can carry (RL-78). */
export type ClaimMark = 'source-says' | 'flynn-saw' | 'tested' | 'disputed';

export interface ArticleApplies {
  model?: string;
  hw_rev?: string;
  firmware?: string;
}

export interface ArticleClaim {
  text: string;
  /** null: the stored mark was not one of the four, so none is claimed. */
  mark: ClaimMark | null;
  applies: ArticleApplies;
  source: string | null;
  at: number | null;
}

export interface ArticleFileVersion {
  blob: string;
  size: number;
  mime: string;
  at: number;
  by: string;
  caption: string | null;
}

/** One attached file: the newest version, how many there are, and the older ones. */
export interface ArticleFile extends ArticleFileVersion {
  name: string;
  versions: number;
  older: ArticleFileVersion[];
}

export interface ArticleVersion {
  v: number;
  t: number;
  by: string;
  prov: Prov;
  what: string;
  fields: string[];
}

/** The reader section of a Codex article (kind article). Text is plain Markdown source, never HTML. */
export interface ArticleView {
  type: string;
  area: string | null;
  why: string | null;
  body: string | null;
  notes: string | null;
  tags: string[];
  need: string[];
  applies: ArticleApplies;
  claims: ArticleClaim[];
  pinned: boolean;
  favorite: boolean;
  label: string | null;
  files: ArticleFile[];
  current: number;
  versions: ArticleVersion[];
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
  /** Absent from an answer by a server that does not know attachments yet. */
  attachments?: ItemAttachment[];
  history: ItemHistoryEntry[];
  /** Only for a Codex article: the reader view. Its `fields` is empty. */
  article?: ArticleView;
}

export function getItem(id: string, signal?: AbortSignal): Promise<ItemResponse> {
  return getJson<ItemResponse>(`/items/${encodeURIComponent(id)}`, signal);
}

/** The address of an attached file. The hash comes from the server and is plain hex. */
export function blobHref(hash: string): string {
  return `/api/v1/blob/${encodeURIComponent(hash)}`;
}

/** A byte count in plain words: "12 bytes", "3.4 KB", "2.0 MB". */
export function sizeText(n: number): string {
  if (n < 1024) return `${n} ${n === 1 ? 'byte' : 'bytes'}`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1024 * 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(1)} MB`;
  return `${(n / (1024 * 1024 * 1024)).toFixed(1)} GB`;
}

/** The quiet "who made this" mark: a short word and what it means. */
export const PROV: Record<Prov, { word: string; means: string }> = {
  flynn: { word: 'Flynn', means: 'Written by Flynn' },
  agent: { word: 'Agent', means: 'Written by an agent: a guess until Flynn confirms it' },
  outside: { word: 'Outside', means: 'Came from an outside source (a connector or a service)' },
};

/** The visible label of a claim mark, and what it means. */
export const MARK: Record<ClaimMark, { word: string; means: string }> = {
  'source-says': { word: 'Source says', means: 'Taken from a manual, page or other source; not checked here' },
  'flynn-saw': { word: 'Flynn saw', means: 'Flynn saw this himself' },
  tested: { word: 'Tested', means: 'Tried and confirmed on the real equipment' },
  disputed: { word: 'Disputed', means: 'Sources or tests disagree about this' },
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
