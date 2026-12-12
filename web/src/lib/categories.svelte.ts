// The ticket categories (GET /api/v1/categories, FT-685): every area and
// sub-category the server knows, hidden ones too, with the open tickets in
// each. Kept in memory for as long as the app is open, so the Categories page,
// the New ticket form and the Area filter share one list. While it is null
// (offline, or an older server) those screens fall back to the categories the
// tickets on this device have.

import { getJson } from './api';

export interface Category {
  /** The record (`CAT-3`) and the version a rename is pinned to. */
  id: string;
  v: string;
  /** `home`, or `home.garden` under it. */
  code: string;
  label: string;
  /** Hidden itself, or under a hidden area. */
  hidden: boolean;
  /** Open tickets filed under this very code (not its sub-categories). */
  open: number;
}

export const categories = $state<{ list: Category[] | null; unsortedOpen: number; failed: boolean }>({
  list: null,
  unsortedOpen: 0,
  failed: false,
});

/** The newest ask: an older, slower answer (or one from before a sign-out) is dropped. */
let seq = 0;

const rowOf = (r: unknown): Category | null => {
  const o = (r ?? {}) as Record<string, unknown>;
  if (typeof o.id !== 'string' || typeof o.v !== 'string' || typeof o.code !== 'string' || typeof o.label !== 'string') return null;
  return { id: o.id, v: o.v, code: o.code, label: o.label, hidden: o.hidden === true, open: typeof o.open === 'number' ? o.open : 0 };
};

/** Ask the server again. Resolves with what it answered, or null when it could not be read: that keeps the last list and says so in `failed`. */
export async function loadCategories(): Promise<Category[] | null> {
  const mine = ++seq;
  try {
    const r = await getJson<{ unsorted_open?: unknown; categories?: unknown }>('/categories');
    if (!Array.isArray(r.categories)) throw new Error('not a list');
    const rows = r.categories.map(rowOf).filter((c) => c !== null);
    if (mine !== seq) return rows;
    categories.list = rows;
    categories.unsortedOpen = typeof r.unsorted_open === 'number' ? r.unsorted_open : 0;
    categories.failed = false;
    return rows;
  } catch {
    if (mine === seq) categories.failed = true;
    return null;
  }
}

/**
 * A category the server just added, put in the list by hand when the list
 * could not be read again, so it can be picked. It has no id until then.
 */
export function noteAdded(code: string, label: string) {
  if (categories.list && !categories.list.some((c) => c.code === code)) {
    categories.list.push({ id: '', v: '', code, label, hidden: false, open: 0 });
  }
}

/** Signed out: nothing of it stays. */
export function clearCategories() {
  seq += 1;
  categories.list = null;
  categories.unsortedOpen = 0;
  categories.failed = false;
}

/** The area of a code: `home` for `home.garden`, and for `home` itself. */
export const areaCode = (code: string): string => code.split('.')[0]!;
export const isArea = (c: Category): boolean => !c.code.includes('.');

/** The codes a ticket can be filed under now, or null when the list is not known. */
export function liveCodes(list: Category[] | null): string[] | null {
  return list ? list.filter((c) => !c.hidden).map((c) => c.code) : null;
}

/** The longest part of a code the server takes. */
const MAX_PART = 40;

/** The code made from a typed name: "Research & Development" is `research-development`. Empty when the name has no letter or digit a code can hold. */
export function codeOf(name: string): string {
  return name
    .normalize('NFKD')
    .replace(/\p{M}+/gu, '')
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+/, '')
    .slice(0, MAX_PART)
    .replace(/-+$/, '');
}

/** Why a new category cannot have this code, in plain words, or '' when it can. */
export function codeTaken(code: string, list: Category[]): string {
  if (code === 'unsorted') return '“Unsorted” is built in. Pick another name.';
  const had = list.find((c) => c.code === code);
  if (!had) return '';
  if (had.hidden) return `“${had.label}” already uses this code and is hidden. Show it again on the Categories page, or pick another name.`;
  return `“${had.label}” already uses this code. Pick another name.`;
}
