import { expect, test } from './fixtures';
import { mockApi, newState, type MockState } from './mockapi';
import type { Page } from '@playwright/test';

// Light as status (FT-263) and The Line (FT-264) against the mocked Home
// routes. All data is synthetic. What is checked: the tab title, tab icon,
// status-bar tint, the edge and the Line each follow the real answers in all
// four states (ok, needs a look, stale, unknown); nothing moves unless a real
// value changed; and with reduced motion nothing moves at all.

type Obj = Record<string, any>; // eslint-disable-line @typescript-eslint/no-explicit-any

const UP_DEVICE = { id: 'dev-b', name: 'Synthetic panel', state: 'up', word: 'Up', important: false, seen_s_ago: 5 };

/** Make the mock's answers describe one of the four states. */
function setLook(state: MockState, look: 'ok' | 'needs' | 'stale' | 'unknown') {
  const h = state.home.health as Obj;
  const d = state.home.digest as Obj;
  h.arcade = { ...h.arcade, state: 'up', why: [] };
  h.devices = { worst: null, checked: 1, off: 0, targets: [UP_DEVICE] };
  d.needs_flynn = { total: 0, rows: [] };
  if (look === 'needs') {
    d.needs_flynn = { total: 2, rows: [{ id: 'FT-900', kind: 'question', title: 'Synthetic question' }, { id: 'FT-901', kind: 'task', title: null }] };
  } else if (look === 'stale') {
    h.arcade = { ...h.arcade, state: 'stale', why: ['Last reading is old'] };
  } else if (look === 'unknown') {
    h.arcade = { ...h.arcade, state: 'unknown' };
    h.devices = { worst: null, checked: 0, off: 0, targets: [] };
  }
}

async function open(page: Page, look: 'ok' | 'needs' | 'stale' | 'unknown', over: Partial<MockState> = {}) {
  const state = newState({ signedIn: true, ...over });
  setLook(state, look);
  // a fake clock that still runs: lookAgain() jumps it past the light's
  // minimum gap between asks (10 s) instead of waiting
  await page.clock.install();
  await mockApi(page, state);
  await page.goto('/');
  await expect(page.getByTestId('the-line')).toBeVisible();
  return state;
}

const healthAsks = (s: MockState) => s.urls.filter((u) => u.includes('/api/v1/home/health')).length;

/** Ask again the way a returning tab does, and wait until both askers (Home and the light) have. */
async function lookAgain(page: Page, state: MockState) {
  await page.clock.fastForward(11_000);
  const before = healthAsks(state);
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  await expect.poll(() => healthAsks(state)).toBeGreaterThanOrEqual(before + 2);
}

const icon = (page: Page) => page.locator('link[rel="icon"]');
const tint = (page: Page) => page.locator('meta[name="theme-color"]');
// the edge in sight: the docked side menu's on a big screen, the top bar's on a phone
const edge = (page: Page) => page.locator('[data-light-edge]:visible');
const animations = (page: Page) => edge(page).evaluate((el) => el.getAnimations().length);

const CASES = [
  { look: 'ok', title: 'FlynnOS', icon: '/favicon.svg', tint: '#0e1014', line: 'All quiet.' },
  { look: 'needs', title: '(2) FlynnOS', icon: '/favicon-needs.svg', tint: '#2b2112', line: '4 changes since you looked.' },
  { look: 'stale', title: 'FlynnOS (old readings)', icon: '/favicon-stale.svg', tint: '#181b22', line: 'Readings are old.' },
  { look: 'unknown', title: 'FlynnOS', icon: '/favicon-unknown.svg', tint: '#0e1014', line: 'No readings yet.' },
] as const;

for (const c of CASES) {
  test(`light: ${c.look} sets the tab title, icon, tint, edge and the Line`, async ({ page }) => {
    await open(page, c.look);
    await expect(page).toHaveTitle(c.title);
    await expect(icon(page)).toHaveAttribute('href', c.icon);
    await expect(tint(page)).toHaveAttribute('content', c.tint);
    await expect(page.locator('nav[data-light]').first()).toHaveAttribute('data-light', c.look);
    await expect(page.getByTestId('the-line')).toContainText(c.line);
    await expect(page.getByTestId('the-line')).toHaveAttribute('data-light', c.look);
  });
}

test('the count is the real count: questions waiting plus machines that need a look', async ({ page }) => {
  // the stock mock: one question waiting and one device down
  const state = newState({ signedIn: true });
  await mockApi(page, state);
  await page.goto('/');
  await expect(page).toHaveTitle('(2) FlynnOS');
  await expect(page.getByTestId('the-line')).toContainText('1 watched address is down: Synthetic router.');
  // what waits on Flynn is under Notifications, not in the Line (FT-541 audit 2)
  await expect(page.getByTestId('the-line')).not.toContainText('waiting on you');
});

test('before any answer the light says so instead of claiming quiet', async ({ page }) => {
  const state = newState({ signedIn: true });
  state.home.fail = true;
  await mockApi(page, state);
  await page.goto('/');
  await expect(page.getByRole('heading', { name: 'Since you last looked' })).toBeVisible();
  await expect(page.getByTestId('the-line')).toHaveText('No readings yet.');
  await expect(page).toHaveTitle('FlynnOS');
  await expect(icon(page)).toHaveAttribute('href', '/favicon-unknown.svg');
  // no digest, so no claim about what waits or what changed
  await expect(page.getByTestId('the-line')).not.toContainText('Nothing');
});

test('when asking fails the last answer stays and the light turns stale', async ({ page }) => {
  const state = await open(page, 'ok');
  await expect(page).toHaveTitle('FlynnOS');
  state.home.fail = true;
  await lookAgain(page, state);
  await expect(page).toHaveTitle('FlynnOS (old readings)');
  await expect(icon(page)).toHaveAttribute('href', '/favicon-stale.svg');
  // the old values are not turned into claims: "nothing waits" and "nothing
  // new" need a fresh answer, and a kept count is marked old
  const line = page.getByTestId('the-line');
  await expect(line).not.toContainText('Nothing waits on you.');
  await expect(line).not.toContainText('Nothing new');
  await expect(line).toContainText('4 changes since you looked (old reading).');
  await expect(line).toContainText('Readings are old.');
});

test('the light asks at most once per 10 seconds and only while the tab is visible', async ({ page }) => {
  const state = await open(page, 'ok');
  const asks = () => healthAsks(state);
  await page.clock.fastForward(11_000);
  const before = asks();
  // a burst of cues inside one gap: Home asks on each (its own asker), the light once
  await page.evaluate(() => {
    for (let i = 0; i < 5; i++) document.dispatchEvent(new Event('visibilitychange'));
  });
  await expect.poll(asks).toBeGreaterThanOrEqual(before + 2);
  await page.waitForTimeout(300);
  // Home: 5 asks, the light: 1 ask
  expect(asks()).toBeLessThanOrEqual(before + 6);
});

test('the light follows a real change, and back', async ({ page }) => {
  const state = await open(page, 'ok');
  await expect(page).toHaveTitle('FlynnOS');
  setLook(state, 'needs');
  await lookAgain(page, state);
  await expect(page).toHaveTitle('(2) FlynnOS');
  await expect(icon(page)).toHaveAttribute('href', '/favicon-needs.svg');
  setLook(state, 'ok');
  await lookAgain(page, state);
  await expect(page).toHaveTitle('FlynnOS');
  await expect(icon(page)).toHaveAttribute('href', '/favicon.svg');
});

test('the light is on every screen, not only Home', async ({ page }) => {
  const state = await open(page, 'needs');
  await expect(page).toHaveTitle('(2) FlynnOS');
  await page.goto('/search');
  await expect(page.getByRole('main')).toBeVisible();
  await expect(page).toHaveTitle('(2) Search · FlynnOS');
  await page.goto('/i/FT-1');
  await expect(page).toHaveTitle('(2) FT-1 · FlynnOS');
  expect(state.urls.some((u) => u.includes('/api/v1/home/health'))).toBe(true);
});

test('nothing animates while the values do not change', async ({ page }) => {
  const state = await open(page, 'needs');
  await expect(page).toHaveTitle('(2) FlynnOS');
  for (let i = 0; i < 3; i++) await lookAgain(page, state);
  await page.waitForTimeout(150);
  await expect(edge(page)).not.toHaveClass(/flash/);
  expect(await animations(page)).toBe(0);
  expect(await page.evaluate(() => document.getAnimations().length)).toBe(0);
});

test('a real change flashes the edge once', async ({ page }) => {
  const state = await open(page, 'ok');
  expect(await animations(page)).toBe(0);
  setLook(state, 'needs');
  await lookAgain(page, state);
  await expect(page).toHaveTitle('(2) FlynnOS');
  await expect(edge(page)).toHaveClass(/flash/);
  expect(await animations(page)).toBe(1);
});

test('with reduced motion nothing animates, even when a value changes', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  const state = await open(page, 'ok');
  setLook(state, 'needs');
  await lookAgain(page, state);
  await expect(page).toHaveTitle('(2) FlynnOS');
  expect(await animations(page)).toBe(0);
  // no keyframe animation anywhere (a browser may still report a finished
  // 0.01 ms colour transition, which is not movement)
  expect(await page.evaluate(() => document.getAnimations().filter((a) => a instanceof CSSAnimation).length)).toBe(0);
});

test('the edge is never the only signal: the state is also in words', async ({ page }) => {
  await open(page, 'needs');
  // the tab title carries the count (and the Notifications bubble the rows); the Line never claims quiet
  await expect(page.getByTestId('the-line')).not.toContainText('All quiet.');
  await expect(page).toHaveTitle(/\(2\)/);
  // the edge itself is decoration and is hidden from assistive tech
  await expect(edge(page)).toHaveAttribute('aria-hidden', 'true');
});

// ---- The Line ----

test('the Line is built from templates and real values only', async ({ page }) => {
  await open(page, 'ok');
  const line = page.getByTestId('the-line');
  await expect(line).toHaveText(/^All quiet\.\s*4 changes since you looked\.$/);
});

test('the Line says nothing new when nothing changed, and leaves out the changes without a mark', async ({ page }) => {
  const state = newState({ signedIn: true });
  setLook(state, 'ok');
  state.home.digest = { ...state.home.digest, changed_total: 0, groups: [] };
  await mockApi(page, state);
  await page.goto('/');
  await expect(page.getByTestId('the-line')).toContainText('Nothing new since you looked.');

  const none = newState({ signedIn: true });
  setLook(none, 'ok');
  none.home.digest = { ...none.home.digest, mode: 'none', since: null, since_ms: null, changed_total: 0, groups: [] };
  await mockApi(page, none);
  await page.goto('/');
  await expect(page.getByTestId('the-line')).toContainText('All quiet.');
  await expect(page.getByTestId('the-line')).not.toContainText('since you looked');
});

const tileBase = { source: 'home_assistant', provenance: 'outside', now_ms: 1_760_000_000_000 };
const battery = (status: 'ok' | 'stale') => [{ id: 'sensor.battery', label: 'Battery', status, state: '84', unit: '%', changed_ms: 1 }];

test('the Line has the battery only while Home Assistant is alive and the value fresh', async ({ page }) => {
  const fresh = newState({
    signedIn: true,
    tiles: {
      ...tileBase,
      configured: true,
      link: 'up',
      heard_ms: tileBase.now_ms,
      tiles: [{ id: 'power', label: 'Power', state: 'fresh', age_s: null, entities: battery('ok') }],
    },
  });
  setLook(fresh, 'ok');
  await mockApi(page, fresh);
  await page.goto('/');
  await expect(page.getByTestId('the-line')).toContainText('Battery 84%.');

  const old = newState({
    signedIn: true,
    tiles: {
      ...tileBase,
      configured: true,
      link: 'down',
      heard_ms: tileBase.now_ms - 600_000,
      tiles: [{ id: 'power', label: 'Power', state: 'stale', age_s: 600, entities: battery('stale') }],
    },
  });
  setLook(old, 'ok');
  await mockApi(page, old);
  await page.goto('/');
  await expect(page.getByTestId('the-line')).toContainText('Home Assistant is not answering.');
  // a number that is not fresh is never put in the sentence
  await expect(page.getByTestId('the-line')).not.toContainText('84');
});

test('the battery phrase needs exactly one clear battery percentage', async ({ page }) => {
  const mk = (entities: unknown[]) =>
    newState({
      signedIn: true,
      tiles: {
        ...tileBase,
        configured: true,
        link: 'up',
        heard_ms: tileBase.now_ms,
        tiles: [{ id: 'power', label: 'Power', state: 'fresh', age_s: null, entities }],
      },
    });
  const ent = (id: string, label: string, state: string, unit: string) => ({ id, label, status: 'ok', state, unit, changed_ms: 1 });
  const cases: [string, unknown[], string | null][] = [
    // a temperature is not the battery level: the one percentage is used
    ['temperature and level', [ent('a', 'Battery temperature', '31', '°C'), ent('b', 'Battery', '84', '%')], 'Battery 84%.'],
    // two percentages that both look like batteries: say nothing
    ['two batteries', [ent('a', 'Battery', '84', '%'), ent('b', 'Battery backup', '60', '%')], null],
    // "batteries" is not the word battery, and a % without it is not a battery
    ['not a battery', [ent('a', 'Solar', '84', '%'), ent('b', 'Batteries total', '5', '%')], null],
    // temperature only: no percentage at all
    ['no percentage', [ent('a', 'Battery temperature', '31', '°C')], null],
  ];
  for (const [name, entities, phrase] of cases) {
    const state = mk(entities);
    setLook(state, 'ok');
    await mockApi(page, state);
    await page.goto('/');
    await expect(page.getByTestId('the-line'), name).toContainText('All quiet.');
    if (phrase) await expect(page.getByTestId('the-line'), name).toContainText(phrase);
    else await expect(page.locator('[data-phrase="battery"]'), name).toHaveCount(0);
  }
});

test('a phrase whose part is missing from the page goes to the top of Home', async ({ page }) => {
  await open(page, 'ok');
  await page.evaluate(() => document.getElementById('h-digest')?.remove());
  await page.evaluate(() => window.scrollTo({ top: 400 }));
  await page.getByTestId('the-line').getByRole('link', { name: /since you looked/ }).click();
  await expect(page).toHaveURL(/\/$/);
  expect(await page.evaluate(() => window.scrollY)).toBe(0);
});

test('each phrase is a link with a 44px target that goes to its part of the page', async ({ page }) => {
  await open(page, 'ok');
  const links = page.getByTestId('the-line').getByRole('link');
  // the phrases arrive with the digest and the health strip: wait for them, same bar
  await expect.poll(() => links.count()).toBeGreaterThan(1);
  for (const l of await links.all()) {
    const box = await l.boundingBox();
    expect(box?.height ?? 0).toBeGreaterThanOrEqual(44);
  }
  await page.getByTestId('the-line').getByRole('link', { name: /since you looked/ }).click();
  await expect(page.getByRole('heading', { name: 'Since you last looked' })).toBeFocused();
});
