// Search on the server (FT-2011): GET /api/v1/search looks in titles, bodies
// and comments, which the copy on this device does not hold.

import { getJson } from './api';

export interface SearchHit {
  id: string;
  kind: string;
  title: string;
  status: string | null;
  open: boolean;
  /** The section it was found in, or `comment`. */
  where: string | null;
  snippet: string;
  /** The found words in the snippet, as `[from, to]` string positions. */
  marks: [number, number][];
  /** The part of the item the words are in: `c12`, or a heading's name. */
  anchor?: string;
  /** An asset nobody has confirmed yet. */
  unconfirmed?: boolean;
  /** The page a hit opens, when it is not an item (a help page). */
  href?: string;
}

export interface SearchGroup {
  type: string;
  count: number;
  hits: SearchHit[];
}

export interface SearchAnswer {
  jump: { id: string; kind: string; title: string; status: string | null } | null;
  groups: SearchGroup[];
  /** The server's index reached its memory limit. */
  titles_only?: boolean;
}

/** The longest text the server takes. */
export const MAX_SEARCH = 200;

const GROUPS: Record<string, string> = {
  tickets: 'Tickets',
  codex: 'Codex',
  decisions: 'Decisions and rules',
  notes: 'Notes',
  status: 'Status updates',
  assets: 'Assets',
  devices: 'Devices',
  projects: 'Projects',
  gem: 'Help pages',
};

/** The kinds of result the box can be narrowed to, in the order shown. */
export const TYPES = ['tickets', 'codex', 'decisions', 'notes', 'status', 'assets', 'devices', 'projects', 'gem'] as const;

export interface Narrow {
  /** One of TYPES, or '' for everything. */
  type: string;
  state: '' | 'open' | 'closed';
}

/** What an address such as `/search?in=assets&state=open` asks for. */
export function narrowFrom(query: string): Narrow {
  const q = new URLSearchParams(query);
  const type = q.get('in') ?? '';
  const state = q.get('state');
  return {
    type: (TYPES as readonly string[]).includes(type) ? type : '',
    state: state === 'open' || state === 'closed' ? state : '',
  };
}

/** The words an address such as `/search?q=pump` asks for. */
export function wordsFrom(query: string): string {
  return (new URLSearchParams(query).get('q') ?? '').slice(0, MAX_SEARCH);
}

/** The address that keeps the words and the narrowing across a reload. */
export function narrowHref(path: string, n: Narrow, words = ''): string {
  const q = new URLSearchParams();
  if (words) q.set('q', words.slice(0, MAX_SEARCH));
  if (n.type) q.set('in', n.type);
  if (n.state) q.set('state', n.state);
  const s = q.toString();
  return s ? `${path}?${s}` : path;
}

export function groupLabel(type: string): string {
  return GROUPS[type] ?? 'Other';
}

export function searchServer(
  q: string,
  types: string[],
  state: Narrow['state'],
  signal: AbortSignal,
): Promise<SearchAnswer> {
  // encodeURIComponent, not URLSearchParams: the server reads `+` as itself
  const t = types.length ? `&types=${encodeURIComponent(types.join(','))}` : '';
  const st = state ? `&state=${state}` : '';
  return getJson<SearchAnswer>(`/search?q=${encodeURIComponent(q)}${t}${st}`, signal);
}

/** A title or heading as words: no backticks, and no colon before the one the row adds. */
export const asWords = (s: string): string => s.replaceAll('`', '').replace(/[\s:]+$/, '');

/** A snippet cut into plain and found pieces, to show without any HTML. */
export function pieces(snippet: string, marks: [number, number][]): { text: string; mark: boolean }[] {
  const out: { text: string; mark: boolean }[] = [];
  let at = 0;
  for (const [from, to] of marks) {
    if (from < at || to > snippet.length || to <= from) continue;
    if (from > at) out.push({ text: snippet.slice(at, from), mark: false });
    out.push({ text: snippet.slice(from, to), mark: true });
    at = to;
  }
  if (at < snippet.length) out.push({ text: snippet.slice(at), mark: false });
  return out;
}
