// The actions that exist on every signed-in screen. Each is declared once,
// here: its label, its keyboard shortcut (a desktop extra) and where its
// visible touch control is (STYLE.md, "Touch first").

import { palette, registerActions, type ActionSpec } from './actions.svelte';
import { openCapture } from './capture.svelte';
import { navigate } from './router.svelte';

// the places with a shortcut that are entries in the side menu (a drawer
// behind the menu button on a phone); each entry carries data-action
const GO: [string, string, string][] = [
  ['home', 'Go to Home', 'g h'],
  ['assets', 'Go to Assets', 'g a'],
  ['more', 'Go to More', 'g m'],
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
      // the magnifying glass at the top right of every signed-in screen
      touch: 'button',
      run: () => navigate('search'),
    },
    {
      id: 'nav.security',
      label: 'Go to Security',
      shortcut: 'g y',
      // More > Security, and the palette
      touch: 'menu',
      via: 'more',
      run: () => navigate('security'),
    },
    {
      id: 'nav.index',
      label: 'Go to All screens',
      shortcut: 'g i',
      // More > All screens, and the palette
      touch: 'menu',
      via: 'more',
      run: () => navigate('index'),
    },
    {
      id: 'nav.review',
      label: 'Go to Review',
      shortcut: 'g r',
      // More > Review, and the palette
      touch: 'menu',
      via: 'more',
      run: () => navigate('review'),
    },
  ];
  return registerActions(specs);
}
