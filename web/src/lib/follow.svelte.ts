// "Show me" follow mode (FT-283, F-065.3): Claude can put an existing Portal
// page on Flynn's open tab. The server sends a `show` event to every open
// stream; this file decides whether THIS tab moves.
//
// A tab moves only when all of these hold:
// - signed in, and following is not paused on this device (Pause is one tap
//   in the top bar pointer, FollowMark.svelte, or Settings; kept in localStorage);
// - it is the most recently active tab of this device (BroadcastChannel tells
//   the tabs which one was touched last; without BroadcastChannel, a visible
//   tab);
// - the path passes followAllowed (the twin of the server's allowlist);
// - it is not on a page it must not be moved from (sign-in, enrol, security,
//   approval, the extension's authorize tap, or an address that is not a
//   screen): there the show is dropped;
// - it is on a screen a show may move it from (MOVABLE_FROM); on any other
//   screen the marker offers "Open" instead;
// - nothing is mid-edit: no sheet or dialog open, no form field focused, no
//   text typed in a text box (the Capture box, a hand-off note). Then the tab
//   stays and the marker offers "Open" instead.
// A tab acts on one show once (the seq is remembered on the device), so the
// replay a reconnecting stream gets does not move it again.

import { followAllowed, nameOf } from './followAllowed';
import { goTo, here, pushHere, route, screenOf, type ViewId } from './router.svelte';
import { status } from './status.svelte';
import type { ShowNotice } from './types';

const PAUSE_KEY = 'flynn.follow.paused';
const SEEN_KEY = 'flynn.follow.seen';
const CHANNEL = 'flynn-follow';
/** How many show seqs the device remembers as handled. */
const SEEN_CAP = 20;

/** Screens a show may move a tab away from; other screens are offered "Open". */
const MOVABLE_FROM: readonly ViewId[] = ['home', 'search', 'capture', 'assets', 'more', 'github', 'item', 'views'];
/** Screens where a show is dropped: no move and no offer (nor on an unknown address). */
const NEVER_ON: readonly ViewId[] = ['signin', 'enrol', 'security', 'approve', 'ext-authorize'];
/** Input types that hold typed text (a draft that a move would lose). */
const TEXT_TYPES = new Set(['text', 'search', 'email', 'url', 'tel', 'number', 'password']);

export interface Shown {
  path: string;
  label: string;
}

function readPaused(): boolean {
  try {
    return localStorage.getItem(PAUSE_KEY) === '1';
  } catch {
    return false;
  }
}

class Follow {
  /** Paused on this device: shows are ignored. */
  paused = $state(readPaused());
  /** This tab is the most recently active one of this device (the one that follows). */
  active = $state(true);
  /** The last show that moved this tab, and the screen it landed on. */
  shown = $state<(Shown & { at: string }) | null>(null);
  /** A show that was not followed (mid-edit, or a screen it does not move from): offered. */
  pending = $state<Shown | null>(null);
  /**
   * Counts the times the address changed under the screen: a show's move, or
   * a step Back or Forward (which can now land on the same screen with another
   * address). A screen that reads its address once (Views) is redrawn.
   */
  moves = $state(0);

  /** Following Claude: on by default, off while paused. */
  get following(): boolean {
    return !this.paused;
  }
}

export const follow = new Follow();

/** Where this tab is now, as the shown marker compares it. */
export function screenKey(): string {
  return `${route.view}|${route.id ?? ''}`;
}

function savePaused(on: boolean) {
  follow.paused = on;
  try {
    if (on) localStorage.setItem(PAUSE_KEY, '1');
    else localStorage.removeItem(PAUSE_KEY);
  } catch {
    // private mode: the pause holds for this tab only
  }
}

export function pause() {
  savePaused(true);
  follow.pending = null;
}

export function resume() {
  savePaused(false);
}

// ---- which tab is the most recently active ----

const tabId = Math.random().toString(36).slice(2) + Date.now().toString(36);
let channel: BroadcastChannel | null = null;
/** The latest activity heard of: which tab, when. null: that tab went away. */
let last: { id: string; t: number } | null = null;

function claim() {
  const t = Date.now();
  if (last?.id === tabId && t - last.t < 1000) return;
  last = { id: tabId, t };
  follow.active = true;
  channel?.postMessage({ type: 'active', id: tabId, t });
}

function isActiveTab(): boolean {
  if (!channel) return document.visibilityState === 'visible';
  if (last === null) return document.visibilityState === 'visible' && document.hasFocus();
  return last.id === tabId;
}

// ---- shows handled on this device ----

function seen(): number[] {
  try {
    const v: unknown = JSON.parse(localStorage.getItem(SEEN_KEY) ?? '[]');
    return Array.isArray(v) ? v.filter((x): x is number => typeof x === 'number') : [];
  } catch {
    return [];
  }
}

// a plain set on purpose: bookkeeping, never drawn
// eslint-disable-next-line svelte/prefer-svelte-reactivity
const seenHere = new Set<number>();

function markSeen(seq: number) {
  seenHere.add(seq);
  try {
    localStorage.setItem(SEEN_KEY, JSON.stringify([...seen().filter((s) => s !== seq), seq].slice(-SEEN_CAP)));
  } catch {
    // remembered for this tab only
  }
}

// ---- deciding ----

/** Is this tab on a screen where a show is dropped? */
function neverHere(): boolean {
  return !screenOf(route.view) || NEVER_ON.includes(route.view as ViewId);
}

function midEdit(): boolean {
  if (route.sheet || document.querySelector('dialog[open]')) return true;
  const a = document.activeElement;
  if (a instanceof HTMLElement && (a.isContentEditable || a.matches('input, textarea, select'))) return true;
  for (const el of document.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>('input, textarea')) {
    if (el.disabled || el.readOnly) continue;
    if (el instanceof HTMLInputElement && !TEXT_TYPES.has(el.type)) continue;
    if (el.value.trim() !== '') return true;
  }
  return false;
}

function move(to: Shown) {
  // a step, not a redirect: Back returns to where Flynn was (goTo replaces
  // the entry, so the place is pushed first)
  pushHere();
  goTo(to.path);
  follow.moves += 1;
  follow.pending = null;
  follow.shown = { ...to, at: screenKey() };
}

/** A `show` event (already parsed by events.ts). */
export function onShow(n: ShowNotice) {
  if (status.auth !== 'signed_in' || !followAllowed(n.path)) return;
  if (seenHere.has(n.seq) || seen().includes(n.seq)) return;
  // only the tab that follows takes the show; the others leave it to that one
  if (!isActiveTab()) return;
  markSeen(n.seq);
  if (follow.paused) return;
  const to = { path: n.path, label: n.label || nameOf(n.path) };
  if (here() === to.path) {
    follow.pending = null;
    follow.shown = { ...to, at: screenKey() };
    return;
  }
  // a page Flynn must not be moved from (Security, anything unknown): no move and
  // no offer either, so nothing appears there at a moment Claude picks
  if (neverHere()) return;
  if (!MOVABLE_FROM.includes(route.view as ViewId) || midEdit()) {
    follow.pending = to;
    return;
  }
  move(to);
}

/** The marker's Open button: go to the offered page (a tap, so from anywhere). */
export function openPending() {
  const p = follow.pending;
  if (!p || !followAllowed(p.path) || status.auth !== 'signed_in') return;
  // a form with something typed objects to a page being left; ask it, as the top bar's "?" does
  const free = dispatchEvent(new Event('beforeunload', { cancelable: true }));
  if (!free && !confirm('Leave this page? What you typed here is lost.')) return;
  move(p);
}

export function dismissPending() {
  follow.pending = null;
}

/** Start tracking activity and the pause (while signed in); returns the cleanup. */
export function startFollow(): () => void {
  if (typeof BroadcastChannel === 'function') {
    channel = new BroadcastChannel(CHANNEL);
    channel.onmessage = (e: MessageEvent<unknown>) => {
      const m = e.data as { type?: unknown; id?: unknown; t?: unknown } | null;
      if (!m || typeof m.id !== 'string') return;
      if (m.type === 'active' && typeof m.t === 'number' && (!last || m.t >= last.t)) {
        last = { id: m.id, t: m.t };
        follow.active = m.id === tabId;
      } else if (m.type === 'gone' && last?.id === m.id) {
        last = null;
        follow.active = isActiveTab();
      }
    };
  }
  const onVisible = () => {
    if (document.visibilityState === 'visible') claim();
  };
  const onHide = () => {
    if (last?.id === tabId) channel?.postMessage({ type: 'gone', id: tabId });
  };
  const onStorage = (e: StorageEvent) => {
    if (e.key === PAUSE_KEY) follow.paused = e.newValue === '1';
  };
  // Back or Forward across a show's move: the screen under it may stay the same
  const onPop = () => {
    follow.moves += 1;
  };
  // an offer made elsewhere is dropped on the way into a screen that takes none
  const stopWatch = $effect.root(() => {
    $effect(() => {
      if (neverHere()) follow.pending = null;
    });
  });
  if (document.visibilityState === 'visible') claim();
  else follow.active = false;
  addEventListener('pointerdown', claim, { capture: true, passive: true });
  addEventListener('keydown', claim, { capture: true });
  addEventListener('focus', claim);
  addEventListener('pagehide', onHide);
  addEventListener('storage', onStorage);
  addEventListener('popstate', onPop);
  document.addEventListener('visibilitychange', onVisible);
  return () => {
    onHide();
    stopWatch();
    removeEventListener('pointerdown', claim, { capture: true });
    removeEventListener('keydown', claim, { capture: true });
    removeEventListener('focus', claim);
    removeEventListener('pagehide', onHide);
    removeEventListener('storage', onStorage);
    removeEventListener('popstate', onPop);
    document.removeEventListener('visibilitychange', onVisible);
    channel?.close();
    channel = null;
    last = null;
  };
}
