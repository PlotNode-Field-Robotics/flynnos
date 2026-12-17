// The boot screen's state (FT-52). Port of the old Mac PORTAL boot screen:
// check lines, a progress bar, and the same timing (at least BOOT_MIN_MS, and
// until the checks finish; any tap or key skips). Every check here is a real
// answer the Portal gets at start; nothing moves on a timer alone.
//
// Two honest limits: a check that gets no answer within CHECK_CAP_MS is shown
// as failed ("no answer"), so a dead server cannot hold the screen forever;
// and signed out, the screen goes as soon as the session answer is in, so the
// sign-in page and its passkey button are never delayed by it.

import { getDigest, getHealth } from './home';
import { status } from './status.svelte';

export const BOOT_MIN_MS = 1800;
export const CHECK_CAP_MS = 8000;
const SEEN_KEY = 'flynnos-boot-seen';

export type CheckState = 'ok' | 'pending' | 'fail' | 'skipped';
export interface Check {
  id: 'session' | 'api' | 'digest' | 'health' | 'stream';
  label: string;
  state: CheckState;
  detail: string;
}

export const boot = $state({
  visible: false,
  digest: 'pending' as CheckState,
  digestWhy: '',
  health: 'pending' as CheckState,
  healthWhy: '',
  /** The change stream: 'unknown' until it opens (or ends for good). */
  stream: 'unknown' as 'unknown' | 'open' | 'closed',
  /** The caps have run out: a check still waiting is shown as failed. */
  capped: false,
  minElapsed: false,
});

const wait = (state: CheckState, capped: boolean): CheckState => (state === 'pending' && capped ? 'fail' : state);

/** The five checks, from the real state of the app. */
export function checks(): Check[] {
  const c = boot.capped;
  const out: Check[] = [];

  let session: CheckState = 'pending';
  let sessionDetail = 'asking';
  if (status.auth === 'signed_in') [session, sessionDetail] = ['ok', 'passkey session'];
  else if (status.auth === 'signed_out') [session, sessionDetail] = ['skipped', 'signed out'];
  else if (status.auth === 'unreachable') [session, sessionDetail] = ['fail', 'no answer'];
  out.push({ id: 'session', label: 'session', state: wait(session, c), detail: session === 'pending' && c ? 'no answer' : sessionDetail });

  let api: CheckState = 'pending';
  let apiDetail = 'asking';
  if (status.reach === 'up') [api, apiDetail] = ['ok', status.server ? `arcade ${status.server}` : 'answering'];
  else if (status.reach === 'down') [api, apiDetail] = ['fail', 'not reachable'];
  out.push({ id: 'api', label: 'arcade api', state: wait(api, c), detail: api === 'pending' && c ? 'no answer' : apiDetail });

  const signedOut = status.auth === 'signed_out';
  const dep = (s: CheckState, okWhy: string, why: string): [CheckState, string] =>
    signedOut ? ['skipped', 'signed out'] : [wait(s, c), s === 'pending' ? (c ? 'no answer' : 'asking') : s === 'ok' ? okWhy : why || 'failed'];
  const [ds, dd] = dep(boot.digest, 'since last look', boot.digestWhy);
  out.push({ id: 'digest', label: 'digest', state: ds, detail: dd });
  const [hs, hd] = dep(boot.health, 'health strip', boot.healthWhy);
  out.push({ id: 'health', label: 'health strip', state: hs, detail: hd });
  const [ss, sd]: [CheckState, string] = signedOut
    ? ['skipped', 'signed out']
    : boot.stream === 'open'
      ? ['ok', 'change stream open']
      : boot.stream === 'closed'
        ? ['fail', 'stream closed']
        : status.auth === 'unreachable'
          ? ['fail', 'not connected']
        : c
          ? ['fail', 'no answer']
          : ['pending', 'opening'];
  out.push({ id: 'stream', label: 'event stream', state: ss, detail: sd });
  return out;
}

/** Percent done, in steps of the check count. */
export function progress(list: Check[]): number {
  return Math.round((list.filter((x) => x.state !== 'pending').length * 100) / list.length);
}

function seen(): boolean {
  try {
    return sessionStorage.getItem(SEEN_KEY) === '1';
  } catch {
    return false;
  }
}

export function skipBoot() {
  boot.visible = false;
}

/** Show the screen once per tab session and run its checks. Returns the stop function. */
export function startBoot(): () => void {
  if (seen()) return () => {};
  try {
    sessionStorage.setItem(SEEN_KEY, '1');
  } catch {
    /* no storage: it shows on every load, which is fine */
  }
  boot.visible = true;
  const timers = [
    setTimeout(() => (boot.minElapsed = true), BOOT_MIN_MS),
    setTimeout(() => {
      boot.capped = true;
      // the failed lines get their own hold, so "[fail]" is seen before it goes
      boot.minElapsed = false;
      timers.push(setTimeout(() => (boot.minElapsed = true), BOOT_MIN_MS));
    }, CHECK_CAP_MS),
  ];

  getDigest().then(
    () => (boot.digest = 'ok'),
    () => ((boot.digest = 'fail'), (boot.digestWhy = 'not answered')),
  );
  getHealth().then(
    () => (boot.health = 'ok'),
    () => ((boot.health = 'fail'), (boot.healthWhy = 'not answered')),
  );

  const skip = (e: Event) => {
    if (!boot.visible) return;
    // the key or tap that skips is not also a shortcut or a click on the page
    e.stopPropagation();
    // browser shortcuts (reload, copy, ...) still work: they only skip it
    const mod = e instanceof KeyboardEvent && (e.ctrlKey || e.metaKey || e.altKey);
    if (e.type !== 'pointerdown' && !mod) e.preventDefault();
    skipBoot();
  };
  addEventListener('pointerdown', skip, true);
  addEventListener('keydown', skip, true);

  // done: the minimum time has passed and every check has an answer, or
  // signed out and the session answer is in (sign-in is never held)
  const stop = $effect.root(() => {
    $effect(() => {
      if (!boot.visible) return;
      if (status.auth === 'signed_out') return skipBoot();
      if (boot.minElapsed && checks().every((x) => x.state !== 'pending')) skipBoot();
    });
  });

  return () => {
    timers.forEach(clearTimeout);
    removeEventListener('pointerdown', skip, true);
    removeEventListener('keydown', skip, true);
    stop();
  };
}
