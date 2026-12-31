// Links between a ticket and other items (FT-690): the words a link reads as,
// what may be linked, and the ops that write it. The words and the choices
// come from the server's link table (crates/flynnos-links/src/rules.rs, sent
// by crates/flynnosd/src/portal_item.rs); nothing here lists a link type.

import type { ItemLink, ItemResponse, LinkChoice } from './item';
import type { IndexItem } from './localIndex.svelte';

/** A phrase of the link table with a capital: "blocked by" is "Blocked by". */
export function phrase(says: string): string {
  return says.charAt(0).toUpperCase() + says.slice(1);
}

/** A link in words, seen from the page it is on. An answer from an older server has no words: its type name is shown. */
export function linkWords(l: ItemLink): string {
  const words = phrase(l.says ?? (l.dir === 'out' ? l.ty : `${l.ty} (from)`));
  return l.from_text ? `${words} (mention)` : words;
}

const prefixOf = (id: string): string => id.split('-')[0] ?? '';

/** The items of this device the ticket may be linked to: every kind of end a choice takes, never itself. */
export function linkable(items: readonly IndexItem[], item: ItemResponse): IndexItem[] {
  const ends = new Set((item.link_choices ?? []).flatMap((c) => c.ends));
  return items.filter((i) => i.id !== item.id && ends.has(prefixOf(i.id)));
}

/** The relations the server takes between this ticket and `far`. */
export function choicesFor(item: ItemResponse, far: string): LinkChoice[] {
  return (item.link_choices ?? []).filter((c) => c.ends.includes(prefixOf(far)));
}

/** One choice as a value of the pick list: a type goes both ways, so its name alone is not enough. */
export const choiceKey = (c: LinkChoice): string => `${c.ty}:${c.dir}`;

/** "Blocked by", as the New ticket form writes it (FT-691): the far ticket blocks this one. */
export const BLOCKED_BY: LinkChoice = { ty: 'blocks', dir: 'in', says: 'blocked by', ends: ['FT'] };

/** The op that adds a link. "Blocked by" is the same `blocks` link, written from the other end. */
export function linkOp(me: string, c: LinkChoice, far: string): Record<string, unknown> {
  return c.dir === 'in' ? { op: 'link', from: far, type: c.ty, to: me } : { op: 'link', from: me, type: c.ty, to: far };
}
