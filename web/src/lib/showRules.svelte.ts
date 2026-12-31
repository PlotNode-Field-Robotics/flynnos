// From the bell, Home or Now to the "Rules waiting for you" block on Home.
// The block is drawn once Home has its answer, so it is asked for here and
// scrolls itself into view when it is there.

import { navigate } from './router.svelte';

export const rulesAsked = $state({ on: false });

/** Follow a link to the block in place; a new tab or window keeps the plain link. */
export function showRules(e: MouseEvent) {
  if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
  e.preventDefault();
  rulesAsked.on = true;
  navigate('home');
}
