// The desktop split view of the Tickets list (FT-656): from 1100 px wide the
// list sits on the left and the open ticket on the right. A ticket's own
// address (/i/FT-n) then draws the list screen (views/Views.svelte) with the
// ticket in its right pane, so clicking a row changes the address and the
// right pane while the list keeps its scroll, filters and open groups. Below
// 1100 px nothing changes: the list, then the ticket page, then Back.

import { MediaQuery } from 'svelte/reactivity';
import { route } from './router.svelte';

/** The narrowest window that shows the list and the ticket side by side. */
export const SPLIT_MIN = 1100;

export const splitWide = new MediaQuery(`(min-width: ${SPLIT_MIN}px)`);

/** A ticket's id (FT-n); a Codex article (CDX-n) or anything else opens on its own page. */
export function isTicketId(id: string | null): boolean {
  return id !== null && /^FT-\d+$/.test(id);
}

/** Is the address a ticket that opens in the split view right now? */
export function splitItem(): boolean {
  return route.view === 'item' && isTicketId(route.id) && splitWide.current;
}

// The line between the list and the open ticket can be dragged (FT-669). The
// list's width is kept on this device; each side keeps a usable minimum.

/** The list never gets narrower than this (its chips and rows fit). */
export const LIST_MIN = 380;
/** The ticket pane never gets narrower than this, unless the window leaves no room. */
export const PANE_MIN = 420;
/** The list's width until it is dragged, and after a double-click on the line. */
export const LIST_DEFAULT = 480;
/** The browser-storage key of the dragged width. */
export const LIST_WIDTH_KEY = 'flynnos-tickets-list-width';

/** The widest the list may be beside a pane in a split `total` px wide (the 1 px line between them; never below LIST_MIN). */
export function listMax(total: number): number {
  return Math.max(LIST_MIN, Math.floor(total) - PANE_MIN - 1);
}

/** A width held to the limits of a split `total` px wide (no total known yet: only the minimum holds). */
export function clampList(w: number, total: number): number {
  const hi = total > 0 ? listMax(total) : Number.POSITIVE_INFINITY;
  return Math.round(Math.min(hi, Math.max(LIST_MIN, Number.isFinite(w) ? w : LIST_DEFAULT)));
}

/** The width kept on this device, or the default. */
export function loadListWidth(): number {
  try {
    const raw = localStorage.getItem(LIST_WIDTH_KEY);
    const n = raw === null ? NaN : Number(raw);
    return Number.isFinite(n) && n >= LIST_MIN ? n : LIST_DEFAULT;
  } catch {
    return LIST_DEFAULT;
  }
}

/** Keep the width (the default is kept as nothing). */
export function saveListWidth(w: number) {
  try {
    if (w === LIST_DEFAULT) localStorage.removeItem(LIST_WIDTH_KEY);
    else localStorage.setItem(LIST_WIDTH_KEY, String(Math.round(w)));
  } catch {
    // no storage (private mode): the width lasts for this page only
  }
}
