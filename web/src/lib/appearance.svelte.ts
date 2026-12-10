// Appearance: theme, text size and motion, kept on this device only
// (localStorage, one key, no server). public/theme-init.js applies the saved
// values before first paint; this module is the same rules for the Settings
// screen: read the current choice, change it, apply it to <html>, save it.
//
// The ids here must match public/theme-init.js and the blocks in
// styles/themes.css (scripts/contrast-check.mjs fails CI on drift).

export const THEMES = [
  { id: 'field-kit', name: 'Field Kit', note: 'Deep ink, cool greys, cyan for live. The default.', color: '#0e1014', light: false },
  { id: 'amber-bbs', name: 'Amber BBS', note: 'Warm amber on near black, one monospace face, square corners.', color: '#0c0803', light: false },
  { id: 'neon-tiling', name: 'Neon Tiling', note: 'Blue-black panes, thin bright outlines, magenta for live.', color: '#090912', light: false },
  { id: 'daylight', name: 'Daylight', note: 'Light and high contrast, for sun and the shop.', color: '#f6f3ec', light: true },
] as const;
export type ThemeId = (typeof THEMES)[number]['id'];

export const SIZES = [
  { id: 'small', name: 'Small', sample: 'A' },
  { id: 'default', name: 'Default', sample: 'A' },
  { id: 'large', name: 'Large', sample: 'A' },
  { id: 'larger', name: 'Larger', sample: 'A' },
  { id: 'largest', name: 'Largest', sample: 'A' },
] as const;
export type SizeId = (typeof SIZES)[number]['id'];

export const MOTIONS = [
  { id: 'full', name: 'Full' },
  { id: 'reduced', name: 'Reduced' },
] as const;
export type MotionId = (typeof MOTIONS)[number]['id'];

export const STORAGE_KEY = 'flynnos.appearance';

export interface Appearance {
  theme: ThemeId;
  size: SizeId;
  motion: MotionId;
}

function oneOf<T extends { id: string }>(list: readonly T[], v: unknown): T['id'] | null {
  return list.find((x) => x.id === v)?.id ?? null;
}

function asks(q: string): boolean {
  try {
    return typeof matchMedia === 'function' && matchMedia(q).matches;
  } catch {
    return false;
  }
}

/** What is saved, with the device's own preferences only for what is missing. */
function read(): Appearance {
  let saved: Record<string, unknown> = {};
  try {
    const raw = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? 'null');
    if (raw && typeof raw === 'object') saved = raw as Record<string, unknown>;
  } catch {
    saved = {};
  }
  return {
    theme: oneOf(THEMES, saved.theme) ?? (asks('(prefers-color-scheme: light)') ? 'daylight' : 'field-kit'),
    size: oneOf(SIZES, saved.size) ?? 'default',
    motion: oneOf(MOTIONS, saved.motion) ?? (asks('(prefers-reduced-motion: reduce)') ? 'reduced' : 'full'),
  };
}

export const appearance = $state<Appearance>(read());

/** Put the current choice on <html> and the browser-bar meta tags. */
function apply() {
  const root = document.documentElement;
  root.setAttribute('data-theme', appearance.theme);
  root.setAttribute('data-size', appearance.size);
  root.setAttribute('data-motion', appearance.motion);
  const theme = THEMES.find((t) => t.id === appearance.theme);
  document.querySelector('meta[name="theme-color"]')?.setAttribute('content', theme?.color ?? '#0e1014');
  document.querySelector('meta[name="color-scheme"]')?.setAttribute('content', theme?.light ? 'light' : 'dark');
}

function save() {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify({ v: 1, ...appearance }));
  } catch {
    // storage is off (private mode): the choice lasts until the page closes
  }
}

export function setTheme(id: ThemeId) {
  appearance.theme = id;
  apply();
  save();
}

export function setSize(id: SizeId) {
  appearance.size = id;
  apply();
  save();
}

export function setMotion(id: MotionId) {
  appearance.motion = id;
  apply();
  save();
}

/** Called once at start: make <html> match the stored choice (theme-init.js did it already; this covers a missing script). */
export function startAppearance() {
  apply();
  save();
  // another tab changed it: follow
  window.addEventListener('storage', (e: StorageEvent) => {
    if (e.key !== STORAGE_KEY) return;
    Object.assign(appearance, read());
    apply();
  });
}
