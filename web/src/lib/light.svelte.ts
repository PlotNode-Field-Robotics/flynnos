// The app-wide answer behind "Light as status" and "The Line". It asks the two
// Home routes itself (every minute while the tab is visible, when the change
// stream speaks, when the tab comes back) so the tab icon follows real values
// on every screen, not only on Home. Before the first answer there is no data
// and the light says so; when asking fails the last answer stays and the light
// says it is old.

import { getDigest, getHealth } from './home';
import { CHROME, deriveLight, tabTitle, type Light } from './lightState';
import type { DigestResponse, HealthStrip } from './types';

export const POLL_MS = 60_000;

export const light = $state({
  health: null as HealthStrip | null,
  digest: null as DigestResponse | null,
  failed: false,
  okAt: null as number | null,
  now: Date.now(),
  /** Moves only when the state or the count really changed: the one cue to flash. */
  pulse: 0,
});

let lastKey: string | null = null;

export function lightNow(): Light {
  return deriveLight(light);
}

function settle() {
  light.now = Date.now();
  const l = lightNow();
  const key = `${l.state}:${l.count}`;
  if (lastKey !== null && key !== lastKey) light.pulse += 1;
  lastKey = key;
}

let inflight: AbortController | undefined;

export async function refreshLight(): Promise<void> {
  inflight?.abort();
  const ac = new AbortController();
  inflight = ac;
  const [h, d] = await Promise.allSettled([getHealth(ac.signal), getDigest(null, ac.signal)]);
  if (ac.signal.aborted) return;
  if (h.status === 'fulfilled') light.health = h.value;
  if (d.status === 'fulfilled') light.digest = d.value;
  light.failed = h.status === 'rejected' || d.status === 'rejected';
  if (h.status === 'fulfilled' || d.status === 'fulfilled') light.okAt = Date.now();
  settle();
}

/** Ask now and then every POLL_MS while visible. Returns the stop. */
export function startLight(): () => void {
  void refreshLight();
  const timer = setInterval(() => {
    if (document.visibilityState === 'visible') void refreshLight();
    else settle();
  }, POLL_MS);
  const onVisible = () => {
    if (document.visibilityState === 'visible') void refreshLight();
  };
  document.addEventListener('visibilitychange', onVisible);
  addEventListener('online', onVisible);
  return () => {
    clearInterval(timer);
    document.removeEventListener('visibilitychange', onVisible);
    removeEventListener('online', onVisible);
    inflight?.abort();
    lastKey = null;
    light.health = null;
    light.digest = null;
    light.failed = false;
    light.okAt = null;
    light.pulse = 0;
  };
}

/** Put the state on the tab: title, icon, status-bar tint. Returns the undo. */
export function paintChrome(l: Light): () => void {
  const c = CHROME[l.state];
  document.title = tabTitle(l);
  const icon = document.querySelector<HTMLLinkElement>('link[rel="icon"]');
  if (icon) icon.setAttribute('href', c.icon);
  const tint = document.querySelector<HTMLMetaElement>('meta[name="theme-color"]');
  if (tint) tint.setAttribute('content', c.tint);
  return () => {
    document.title = 'FlynnOS';
    icon?.setAttribute('href', CHROME.ok.icon);
    tint?.setAttribute('content', CHROME.ok.tint);
  };
}
