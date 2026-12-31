// The one place an action is declared (FT-455). An action says, together:
// what it is called, what it does, its keyboard shortcut (a desktop extra),
// and where its visible touch control is. A shortcut with no touch control
// cannot be written: `touch` is required, and the phone e2e check
// (e2e/touch.phone.spec.ts) walks this list and fails when a declared control is not
// on screen. See STYLE.md, "Touch first".

import { untrack } from 'svelte';

/**
 * Where the touch control is:
 * - `button`: a visible button (or link) on the screen, marked
 *   `data-action="<id>"`. Rendered by `<Toolbar ids={[...]}>`, or by a nav link.
 * - `menu`: an entry of the side menu (the drawer on a phone) marked
 *   `data-action="<id>"`; with `via`, a button marked `data-action="<id>"` on
 *   the screen that menu entry opens (one tap further, like All screens > Security).
 * - `palette`: the visible Commands button opens the palette, which lists it.
 *   For rare, screen-wide actions only. The Commands button is hidden for now
 *   (FT-541 audit), so nothing may use this until it is back.
 * - `extra`: a desktop extra that only gathers actions which each have their
 *   own touch control (the palette itself while its button is hidden).
 */
export type Touch = 'button' | 'menu' | 'palette' | 'extra';

export interface ActionSpec {
  /** Stable id: `area.verb`, lower case. The test and the palette use it. */
  id: string;
  /** Plain words, shown on the button and in the palette. */
  label: string;
  /**
   * Optional desktop shortcut: `mod+k` (Cmd on a Mac, Ctrl elsewhere), a
   * single key such as `/`, or a two-key sequence such as `g h`. Never the
   * only way: `touch` says where the control is.
   */
  shortcut?: string;
  /** A second key for the same action, such as `/`. */
  also?: string;
  /** False while the screen on show answers `also` itself. */
  alsoEnabled?: () => boolean;
  touch: Touch;
  /** With `touch: 'menu'`: the key of the menu entry whose screen holds the button. */
  via?: string;
  run: () => void | Promise<void>;
  /** False hides the action everywhere (a button, the palette) and ignores its key. */
  enabled?: () => boolean;
}

let list = $state.raw<ActionSpec[]>([]);

/** Everything registered right now, in registration order. */
export function actions(): readonly ActionSpec[] {
  return list;
}

export function findAction(id: string): ActionSpec | undefined {
  return list.find((a) => a.id === id);
}

/** Declare an action. Returns the function that removes it (call it on destroy). */
export function registerAction(spec: ActionSpec): () => void {
  if (!/^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$/.test(spec.id)) {
    throw new Error(`action id "${spec.id}" must look like area.verb`);
  }
  // untracked: registering from inside an $effect must not make that effect
  // depend on the list it is changing
  untrack(() => {
    list = [...list.filter((a) => a.id !== spec.id), spec];
  });
  return () => {
    // only remove our own: a screen that re-registered the id keeps its copy
    untrack(() => {
      list = list.filter((a) => a !== spec);
    });
  };
}

/** Register several; one cleanup for all. */
export function registerActions(specs: ActionSpec[]): () => void {
  const undo = specs.map(registerAction);
  return () => undo.forEach((u) => u());
}

export function isEnabled(a: ActionSpec): boolean {
  return a.enabled ? a.enabled() : true;
}

// ---- the palette's open state ----

export const palette = $state({ open: false });

// ---- shortcuts ----

const MAC = typeof navigator !== 'undefined' && /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);

/** How a shortcut reads on this device: `⌘K`, `Ctrl K`, `g then h`. */
export function shortcutLabel(s: string): string {
  if (s.includes(' ')) return s.split(' ').join(' then ');
  if (s.startsWith('mod+')) return `${MAC ? '⌘' : 'Ctrl '}${s.slice(4).toUpperCase()}`;
  return s;
}

function typing(t: EventTarget | null): boolean {
  if (!(t instanceof HTMLElement)) return false;
  // a switch or a tick box takes no letters, so a shortcut still works on it
  if (t instanceof HTMLInputElement && (t.type === 'checkbox' || t.type === 'radio')) return false;
  return t.isContentEditable || ['INPUT', 'TEXTAREA', 'SELECT'].includes(t.tagName);
}

/** A readable list of the declared actions, for tests and the palette. */
export function describeActions() {
  return list.map((a) => ({
    id: a.id,
    label: a.label,
    shortcut: a.shortcut ?? null,
    touch: a.touch,
    via: a.via ?? null,
    enabled: isEnabled(a),
  }));
}

/**
 * Install the one keyboard listener. Plain keys and sequences are ignored
 * while typing in a field or when a dialog other than the palette is open;
 * `mod+` shortcuts always work.
 */
export function startShortcuts(): () => void {
  let pending = '';
  let timer: ReturnType<typeof setTimeout> | undefined;
  const clear = () => {
    pending = '';
    clearTimeout(timer);
  };

  const onKey = (e: KeyboardEvent) => {
    if (e.defaultPrevented || e.isComposing || e.altKey) return;
    const live = list.filter(isEnabled);
    const mod = e.metaKey || e.ctrlKey;
    if (mod) {
      clear();
      const key = e.key.toLowerCase();
      const hit = live.find((a) => a.shortcut === `mod+${key}`);
      if (hit) {
        e.preventDefault();
        void hit.run();
      }
      return;
    }
    if (typing(e.target) || document.querySelector('dialog[open]:not([data-palette])')) return;
    if (e.key.length !== 1) return;
    const seq = pending ? `${pending} ${e.key}` : e.key;
    const hit = live.find((a) => a.shortcut === seq || (a.also === seq && (a.alsoEnabled?.() ?? true)));
    if (hit) {
      e.preventDefault();
      clear();
      void hit.run();
      return;
    }
    if (!pending && live.some((a) => a.shortcut?.startsWith(`${e.key} `))) {
      pending = e.key;
      clearTimeout(timer);
      timer = setTimeout(clear, 1200);
      return;
    }
    clear();
  };

  addEventListener('keydown', onKey);
  const w = window as unknown as { __flynnActions?: typeof describeActions };
  w.__flynnActions = describeActions;
  return () => {
    removeEventListener('keydown', onKey);
    clear();
    delete w.__flynnActions;
  };
}
