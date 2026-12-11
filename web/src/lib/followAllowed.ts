// "Show me" (FT-283): the pages Claude may put on this tab, checked again in
// the browser before the tab moves. Pure code, no DOM, so the tests can walk
// every case without a page.
//
// LOCK-STEP: this is the twin of crates/flynnos-portal-api/src/show.rs
// (`check`, `SCREENS`, `REFUSED`, `REFUSED_PREFIXES`, `VIEWS_KEYS`,
// `clean_label`). A Rust test reads the lists below and fails when they
// differ, and both sides run the same case table
// (crates/flynnos-portal-api/src/show_cases.json). Change both together.
//
// An allowlist: only these exact shapes pass; anything else is refused. Never
// an approval, enrol, sign-in or security page, and never a sheet.

import type { ShowNotice } from './types';

export const FOLLOW_SCREENS = ['/', '/search', '/assets', '/github', '/views'] as const;
export const FOLLOW_REFUSED = ['/signin', '/enrol', '/security', '/capture', '/more', '/ext/authorize', '/index', '/review', '/changes', '/help', '/work', '/loops', '/decisions'] as const;
export const FOLLOW_REFUSED_PREFIXES = ['/approve', '/approval'] as const;
export const VIEWS_KEYS = ['kind', 'view', 'sort', 'dir', 'q', 'month'] as const;

export const MAX_PATH_BYTES = 200;
export const MAX_LABEL_CHARS = 80;
const MAX_VALUE_BYTES = 64;
const MAX_PARAMS = 8;

const ITEM_ID = /^[A-Z]{1,3}-[0-9]{1,12}$/;
const FILTER_NAME = /^[a-z][a-z0-9_]{0,31}$/;
const PLAIN_VALUE = /^[A-Za-z0-9._:+-]+$/;
const MONTH = /^[0-9]{4}-(0[1-9]|1[0-2])$/;
// printable ASCII without backslash and percent
const PRINTABLE = /^[\x21-\x24\x26-\x5b\x5d-\x7e]+$/;

function viewsQuery(q: string): boolean {
  const pairs = q.split('&');
  if (pairs.length > MAX_PARAMS) return false;
  const seen = new Set<string>();
  for (const kv of pairs) {
    const at = kv.indexOf('=');
    if (at < 0) return false;
    const k = kv.slice(0, at);
    const v = kv.slice(at + 1);
    if (seen.has(k) || v.includes('=')) return false;
    seen.add(k);
    let ok: boolean;
    if (k === 'dir') ok = v === 'asc' || v === 'desc';
    else if (k === 'month') ok = MONTH.test(v);
    else if ((VIEWS_KEYS as readonly string[]).includes(k) || FILTER_NAME.test(k))
      ok = v.length > 0 && v.length <= MAX_VALUE_BYTES && PLAIN_VALUE.test(v);
    else ok = false;
    if (!ok) return false;
  }
  return true;
}

/** True when a show may move a tab to `path` (the twin of show::check). */
export function followAllowed(path: unknown): path is string {
  if (typeof path !== 'string' || path === '' || path.length > MAX_PATH_BYTES) return false;
  if (!PRINTABLE.test(path)) return false;
  if (path.includes('#')) return false;
  if (!path.startsWith('/') || path.includes('//')) return false;
  const at = path.indexOf('?');
  const p = at < 0 ? path : path.slice(0, at);
  const query = at < 0 ? null : path.slice(at + 1);
  if (p.includes('/.')) return false;
  const lower = p.toLowerCase();
  if (FOLLOW_REFUSED_PREFIXES.some((pre) => lower.startsWith(pre))) return false;
  if (query !== null && query.split('&').some((kv) => (kv.split('=')[0] ?? '').toLowerCase() === 'sheet')) return false;
  if (FOLLOW_REFUSED.some((r) => lower === r || lower.startsWith(`${r}/`))) return false;
  if (p.startsWith('/i/')) return ITEM_ID.test(p.slice(3)) && query === null;
  if (!(FOLLOW_SCREENS as readonly string[]).includes(p)) return false;
  if (query === null) return true;
  return p === '/views' && viewsQuery(query);
}

// bidirectional and invisible formatting characters (as show.rs `invisible`)
const INVISIBLE = /[\u00AD\u061C\u180E\u200B-\u200F\u202A-\u202E\u2060-\u2064\u2066-\u2069\uFEFF]/gu;
// Unicode White_Space, the set Rust's char::is_whitespace uses (JS \s differs at U+0085 and U+FEFF)
const SPACE = /[\t\n\v\f\r \u0085\u00A0\u1680\u2000-\u200A\u2028\u2029\u202F\u205F\u3000]+/u;
// eslint-disable-next-line no-control-regex -- stripping control characters is the point
const CONTROL = /[\u0000-\u001F\u007F-\u009F]/gu;

/** The label as it may be shown (the twin of show::clean_label); plain text, never HTML. */
export function cleanLabel(label: unknown): string {
  if (typeof label !== 'string') return '';
  const words = label
    .split(SPACE)
    .map((w) => w.replace(CONTROL, '').replace(INVISIBLE, ''))
    .filter((w) => w !== '');
  return Array.from(words.join(' ')).slice(0, MAX_LABEL_CHARS).join('').trimEnd();
}

/** A `show` event's data, or null when it is not one we act on (garbage, a refused path). */
export function parseShow(data: unknown): ShowNotice | null {
  if (typeof data !== 'object' || data === null) return null;
  const d = data as Record<string, unknown>;
  if (!followAllowed(d.path)) return null;
  if (typeof d.seq !== 'number' || !Number.isSafeInteger(d.seq) || d.seq < 0) return null;
  return { path: d.path, label: cleanLabel(d.label), seq: d.seq };
}

/** A name for a path, when the label is empty. */
export function nameOf(path: string): string {
  if (path.startsWith('/i/')) return path.slice(3);
  const p = path.split('?')[0];
  if (p === '/') return 'Home';
  if (p === '/views') return 'Views';
  if (p === '/github') return 'GitHub';
  if (p === '/search') return 'Search';
  if (p === '/assets') return 'Assets';
  return path;
}
