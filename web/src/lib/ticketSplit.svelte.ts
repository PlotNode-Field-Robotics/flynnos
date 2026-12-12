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
