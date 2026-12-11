// The actions that exist on every signed-in screen. Each is declared once,
// here: its label, its keyboard shortcut (a desktop extra) and where its
// visible touch control is (STYLE.md, "Touch first").

import { palette, registerActions, type ActionSpec } from './actions.svelte';
import { navigate, type NavView } from './router.svelte';

const GO: [NavView, string, string][] = [
  ['home', 'Go to Home', 'g h'],
  ['search', 'Go to Search', 'g s'],
  ['capture', 'Go to Capture', 'g c'],
  ['assets', 'Go to Assets', 'g a'],
  ['more', 'Go to More', 'g m'],
];

export function registerGlobalActions(): () => void {
  const specs: ActionSpec[] = [
    {
      id: 'palette.open',
      label: 'Commands',
      shortcut: 'mod+k',
      // the Commands button in the top bar of every signed-in screen
      touch: 'button',
      run: () => {
        palette.open = true;
      },
    },
    // the five places: the bottom bar (phone) and the sidebar (desktop) carry
    // a control for each, marked data-action="nav.<place>"
    ...GO.map(
      ([view, label, shortcut]): ActionSpec => ({
        id: `nav.${view}`,
        label,
        shortcut,
        touch: 'button',
        run: () => navigate(view),
      }),
    ),
    {
      id: 'nav.security',
      label: 'Go to Security',
      shortcut: 'g y',
      // More > Security, and the palette
      touch: 'palette',
      run: () => navigate('security'),
    },
    {
      id: 'nav.index',
      label: 'Go to All screens',
      shortcut: 'g i',
      // More > All screens, and the palette
      touch: 'palette',
      run: () => navigate('index'),
    },
    {
      id: 'nav.review',
      label: 'Go to Review',
      shortcut: 'g r',
      // More > Review, and the palette
      touch: 'palette',
      run: () => navigate('review'),
    },
  ];
  return registerActions(specs);
}
