// The shell's own state (FT-541): whether the side menu is open wide or a
// narrow icon rail on a big screen (kept on this device, like Appearance),
// whether the drawer is open on a small one, and which menu entry was picked
// last (so Tickets stays lit, not Views, when both open the same screen).

/** Below this width the side menu is a drawer that slides out over the page. */
export const DRAWER_BELOW = 870;

export const SIDEBAR_KEY = 'flynnos.sidebar';

export type SidebarMode = 'open' | 'rail';

function readMode(): SidebarMode {
  try {
    const raw = JSON.parse(localStorage.getItem(SIDEBAR_KEY) ?? 'null');
    if (raw && typeof raw === 'object' && raw.mode === 'rail') return 'rail';
  } catch {
    // unreadable: the default
  }
  return 'open';
}

export const shell = $state<{ mode: SidebarMode; drawer: boolean; picked: string | null; visit: number }>({
  mode: readMode(),
  drawer: false,
  picked: null,
  visit: 0,
});

export function toggleMode() {
  shell.mode = shell.mode === 'open' ? 'rail' : 'open';
  try {
    localStorage.setItem(SIDEBAR_KEY, JSON.stringify({ v: 1, mode: shell.mode }));
  } catch {
    // storage is off: the choice lasts until the page closes
  }
}

/** The drawer closes by itself when the window grows past the drawer width. */
export function watchWidth(): () => void {
  const mq = matchMedia(`(min-width: ${DRAWER_BELOW}px)`);
  const on = () => {
    if (mq.matches) shell.drawer = false;
  };
  mq.addEventListener('change', on);
  return () => mq.removeEventListener('change', on);
}
