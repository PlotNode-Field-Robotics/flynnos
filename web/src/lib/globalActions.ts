// The actions that exist on every signed-in screen. Each is declared once,
// here: its label, its keyboard shortcut (a desktop extra) and where its
// visible touch control is (STYLE.md, "Touch first").

import { palette, registerActions, type ActionSpec } from './actions.svelte';
import { openCapture } from './capture.svelte';
import { hrefFor, navigate, navigateHref } from './router.svelte';

// the places with a shortcut that are entries in the side menu (a drawer
// behind the menu button on a phone); each entry carries data-action
const GO: [string, string, string][] = [
  ['home', 'Go to Home', 'g h'],
  ['assets', 'Go to Assets', 'g a'],
  // All screens (the page at /more; `g i` as the old index page had)
  ['more', 'Go to All screens', 'g i'],
];

export function registerGlobalActions(): () => void {
  const specs: ActionSpec[] = [
    {
      id: 'palette.open',
      label: 'Commands',
      shortcut: 'mod+k',
      // the Commands button is hidden for now (FT-541 audit, TopBar.svelte):
      // the palette is a desktop extra, and everything it lists has its own
      // touch control (the touch check fails if anything lives only there)
      touch: 'extra',
      run: () => {
        palette.open = true;
      },
    },
    // each is an entry in the side menu, and in the palette
    ...GO.map(
      ([view, label, shortcut]): ActionSpec => ({
        id: `nav.${view}`,
        label,
        shortcut,
        touch: 'menu',
        run: () => navigate(view),
      }),
    ),
    {
      id: 'capture.open',
      label: 'Capture',
      shortcut: 'g c',
      // the + at the top right of every signed-in screen: the Capture dialog
      touch: 'button',
      run: openCapture,
    },
    {
      id: 'nav.search',
      label: 'Go to Search',
      shortcut: 'g s',
      also: '/',
      // the ticket list has its own search box and answers / with it
      alsoEnabled: () => !document.querySelector('input[aria-label="Search tickets"]'),
      // the magnifying glass at the top right of every signed-in screen
      touch: 'button',
      run: () => {
        // already there: put the cursor back in the box
        if (location.pathname === '/search') document.querySelector<HTMLInputElement>('input[type="search"]')?.focus();
        else navigate('search');
      },
    },
    {
      id: 'nav.tickets',
      label: 'Go to Tickets',
      shortcut: 'g t',
      // the Tickets entry in the side menu, and the palette
      touch: 'menu',
      run: () => navigateHref(hrefFor('views') + '?kind=task', 'tickets'),
    },
    {
      id: 'nav.security',
      label: 'Go to Security',
      shortcut: 'g y',
      // All screens > Security, and the palette
      touch: 'menu',
      via: 'more',
      run: () => navigate('security'),
    },
    {
      id: 'nav.review',
      label: 'Go to Review',
      shortcut: 'g r',
      // the Review entry in the side menu, and the palette
      touch: 'menu',
      run: () => navigate('review'),
    },
  ];
  return registerActions(specs);
}
