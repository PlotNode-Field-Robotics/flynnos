// The item page's call (/api/v1/items/{id}), its types (written by hand to
// match crates/flynnosd/src/portal_item.rs) and the plain words it shows.

import { BUILD_HEADER, BUILD_ID, failure, getJson, postJson } from './api';
import type { Proposal, ReplacesLive, Retiring } from './proposal';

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
   * until Flynn writes the field himself. Absent or null: not known, and drawn
   * as unknown, never as Flynn's.
   */
  prov?: Prov | null;
}

/** One attached file (the bytes come from GET /api/v1/blob/{hash}, not the answer). */
export interface ItemAttachment {
  link: string;
  /** 64 lowercase hex digits. */
  hash: string;
  filename: string;
  caption: string | null;
  size: number;
  mime: string;
  /** The server shows this type in the browser (image, PDF, plain text); anything else is saved. */
  inline?: boolean;
  /** Flynn had the file forgotten: there is nothing to open. */
  forgotten?: { at: number };
}

export interface ChildCount {
  done: number;
  /** Open ones and done ones; a canceled child is in neither. */
  total: number;
  open: number;
  /** Every child the page may name, canceled ones too. */
  all: number;
}

export interface ItemPeer {
  id: string;
  kind: string;
  title: string | null;
  /** The other end's status code (FT-673); absent or null when its kind has none to show. */
  status?: string | null;
  /** Whether the other end is closed (FT-673). */
  closed?: boolean;
}

export interface ItemLink {
  /** The link's own record (`LK-n`), what an unlink names. Absent from an older server (before FT-690), like the next two. */
  link?: string;
  ty: string;
  dir: 'out' | 'in';
  /** The link in words, seen from this item: "blocks", "blocked by". */
  says?: string;
  /** Made from a mention in some item's text, not linked by anyone. */
  from_text?: boolean;
  /** A plain unlink takes it away (false: the server wrote it). */
  removable?: boolean;
  /** An item at the other end. */
  id?: string;
  kind?: string;
  title?: string | null;
  /** The other end's status code and whether it is closed (FT-673). */
  status?: string | null;
  closed?: boolean;
  /** An end outside the store (a URL, a GitHub issue), as text. */
  ref?: string;
  external?: boolean;
}

/** One way this ticket may be linked (FT-690), from the server's link table. */
export interface LinkChoice {
  ty: string;
  /** `out`: the link starts at this ticket; `in`: it ends here. */
  dir: 'out' | 'in';
  says: string;
  /** The id prefixes the other end may have (`FT`, `CDX`). */
  ends: string[];
}

export interface ItemHistoryEntry {
  seq: number;
  t: number;
  by: string;
  prov: Prov;
  what: string;
  fields: string[];
  /** What the change did to each plain field (FT-673). Absent from an older server: only the names show. */
  changes?: ItemChange[];
  why: string[];
}

/**
 * One field's change in a history entry (FT-673): old and new value for a
 * short value (`from`/`to`, null for none; a category also has its labels),
 * tags added and removed, or only `edited` for the description and other
 * long values. A sensitive field is never in the list.
 */
export interface ItemChange {
  field: string;
  from?: string | number | boolean | null;
  to?: string | number | boolean | null;
  from_label?: string | null;
  to_label?: string | null;
  added?: string[];
  removed?: string[];
  edited?: boolean;
}

/** The four marks a Codex claim can carry (RL-78). */
export type ClaimMark = 'source-says' | 'flynn-saw' | 'tested' | 'disputed';

export interface ArticleApplies {
  model?: string;
  hw_rev?: string;
  firmware?: string;
}

export interface ArticleClaim {
  /** The claim's stable id (`c1`, `c2`, ...; FT-1031), when the server sends one. */
  id?: string | null;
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
  /** Flynn had the file forgotten: there is nothing to open. */
  forgotten?: { at: number };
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

/**
 * Flynn's I've-read-it state (FT-1031): checked when nobody but he has written
 * since the version he read. `read` is that version; `since` and `agents` say
 * which later version others first changed and who.
 */
export interface ArticleReview {
  state: 'checked' | 'unchecked';
  v: number;
  note: string;
  read?: number;
  by?: string;
  read_at?: number;
  since?: number;
  agents?: string[];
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
  /** The file name of the picture chosen as the cover; absent or null: the first attached. */
  cover?: string | null;
  label: string | null;
  /** Who changed the text after Flynn pinned it (FT-1878), else null. */
  changed_since_pin?: string | null;
  files: ArticleFile[];
  current: number;
  versions: ArticleVersion[];
  /** Absent from a server older than FT-1031: the page then shows no review bar. */
  review?: ArticleReview;
  /**
   * The fields shown exactly as stored, which the edit view may write back
   * (FT-1036). A field with a hidden record id in it is not listed. Absent
   * from an older server: nothing is offered for editing.
   */
  exact?: string[];
  /**
   * The oldest version a rollback may go back to: never past Flynn's own
   * words (C6, FT-1033). Null: none at all (a words article). Absent from an
   * older server: the page offers no rollback.
   */
  rollback_floor?: number | null;
}

/** GET /api/v1/items/{id}?at=N: a Codex article as it stood at version N, its files as they were then. */
export interface ArticleAt {
  id: string;
  at: number;
  current: number;
  t: number;
  by: string;
  prov: Prov;
  title: string | null;
  article: Omit<ArticleView, 'versions' | 'rollback_floor' | 'review' | 'changed_since_pin'>;
}

export function getArticleAt(id: string, at: number, signal?: AbortSignal): Promise<ArticleAt> {
  return getJson<ArticleAt>(`/items/${encodeURIComponent(id)}?at=${at}`, signal);
}

/** One comment on an item, oldest first. The text is plain, never HTML. */
export interface ItemComment {
  no: number;
  t: number;
  by: string;
  prov: Prov;
  body: string;
}

/** One meter of an asset with its latest reading (none yet: no `value`). */
export interface AssetMeter {
  name: string;
  unit: string;
  /** counter, gauge or text. */
  kind: string;
  value?: number | string | null;
  at?: string | null;
  reading?: string | null;
}

/** What an asset's page shows besides its fields (FT-2012). */
export interface AssetView {
  meters: AssetMeter[];
  /** Where it is now; null when it was never placed. */
  location: { place: ItemPeer | null; since: string | null; source: string | null; confirmed: boolean | null } | null;
  /** The items about it, newest change first, at most 10. */
  log: ItemPeer[];
  /** The device records that are this asset. */
  devices: ItemPeer[];
  /** It waits for the owner's confirm (FT-2012). Absent from an older server. */
  waiting?: boolean;
  /** Which of serial, plate and vin he has not confirmed. */
  unchecked?: string[];
  /** Who confirmed it: Flynn, or the agent named. Null while unconfirmed. */
  confirmed?: { you: boolean; agent: string | null } | null;
}

/** GET /api/v1/items/{id} */
export interface ItemResponse {
  /** A proposed rule or procedure, as it is read before a yes (FT-483). */
  proposal?: Proposal;
  /** A live rule: what retiring it needs (FT-483). */
  retire?: Retiring;
  /** A rule that says it replaces rules that are still live. */
  replaces_live?: ReplacesLive;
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
  /** Counts over every child, past the list's cap. Absent from an older server. */
  child_count?: ChildCount;
  links: ItemLink[];
  /** What a ticket or an asset may be linked to, in the order offered. Absent for other items and from an older server. */
  link_choices?: LinkChoice[];
  /** The open tickets that block this one (FT-691). Absent for other items and from an older server. */
  blocked_by?: ItemPeer[];
  /** How many more block it that the page may not name. */
  other_blockers?: number;
  /** Absent from an answer older than photo to fact (FT-292): no files. */
  attachments?: ItemAttachment[];
  history: ItemHistoryEntry[];
  /** Absent from an answer older than the ticket editor (FT-542): none shown. */
  comments?: ItemComment[];
  /**
   * Who holds the item's claim and until when (ms), when a live claim holds it.
   * Absent or null: no claim is drawn.
   */
  claim?: { by: string; until: number } | null;
  /** The display label of the item's category code, and of its area (the part before the first dot). Absent or null: none. */
  category_label?: string | null;
  area_label?: string | null;
  /** The label of every category code, for the picker. The stored value stays the code. */
  category_labels?: Record<string, string> | null;
  /** Only for an asset. */
  asset?: AssetView;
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

/** What stands where a forgotten file's link was. */
export function forgottenText(at: number): string {
  return `Forgotten by Flynn on ${new Intl.DateTimeFormat(undefined, { dateStyle: 'medium' }).format(new Date(at))}`;
}

/** The longest text file read in place; a longer one is opened on its own. */
const MAX_READ = 2 * 1024 * 1024;

/**
 * A file that can be read in place: plain text the server itself says may be
 * shown. Markup (HTML, SVG and the like) never is: the server marks it by its
 * name and sends it only as a download.
 */
export function readsHere(a: ItemAttachment): boolean {
  return a.inline === true && a.mime === 'text/plain' && a.size <= MAX_READ;
}

/** A file drawn as Markdown, by its name. */
export const isMarkdown = (filename: string): boolean => /\.(md|markdown)$/i.test(filename);

/** The text of an attached file. */
export async function blobText(hash: string): Promise<string> {
  const res = await fetch(blobHref(hash), { credentials: 'same-origin', cache: 'no-store', headers: { [BUILD_HEADER]: BUILD_ID } });
  if (!res.ok) throw await failure(res);
  return res.text();
}

/** A byte count in plain words: "12 bytes", "3.4 KB", "2.0 MB". */
export function sizeText(n: number): string {
  if (n < 1024) return `${n} ${n === 1 ? 'byte' : 'bytes'}`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1024 * 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(1)} MB`;
  return `${(n / (1024 * 1024 * 1024)).toFixed(1)} GB`;
}

/** The tag that asks Claude to read an item's photos and PDFs. */
export const READ_ME_TAG = 'read-me';

/** A photo or a PDF: what Claude can read. */
export function readable(a: ItemAttachment): boolean {
  return a.mime.startsWith('image/') || a.mime === 'application/pdf';
}

/** Does the item already carry the mark for Claude? */
export function isMarked(item: Pick<ItemResponse, 'fields'>): boolean {
  const tags = item.fields.find((f) => f.name === 'tags')?.value;
  return Array.isArray(tags) && tags.includes(READ_ME_TAG);
}

/**
 * How to mark a field: `guess` when an agent last wrote it (an AI guess until
 * Flynn writes it), `unknown` when the server could not say who wrote it. Only
 * a field Flynn wrote (or an outside source, which is not a guess) is plain: a
 * missing label is never read as Flynn's.
 */
export function guessKind(f: ItemField): 'guess' | 'unknown' | null {
  if (f.prov === 'agent') return 'guess';
  if (f.prov === 'flynn' || f.prov === 'outside') return null;
  return 'unknown';
}

/** Is this field marked at all (a guess, or of unknown source)? */
export function isGuess(f: ItemField): boolean {
  return guessKind(f) !== null;
}

/** The blob id the read-me route takes for an attachment. */
export function blobId(a: ItemAttachment): string {
  return `blob:sha256:${a.hash}`;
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

/** A category code as the picker shows it: its label, with the area's label before it (`FlynnOS › Home Assistant`); the code itself when nothing names it. */
export function categoryName(code: string, labels: Record<string, string> | null | undefined): string {
  const label = labels?.[code];
  if (!label) return code;
  const area = code.includes('.') ? labels?.[code.slice(0, code.indexOf('.'))] : undefined;
  return area ? `${area} › ${label}` : label;
}
