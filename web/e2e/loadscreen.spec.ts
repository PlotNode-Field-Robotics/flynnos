import type { Page } from '@playwright/test';
import { expect, test } from './fixtures';
import { mockApi, newState } from './mockapi';

// The boot screen (FT-52), ported from the old Mac PORTAL load screen. Its
// check lines are the Portal's real start-up answers. All data is synthetic.

test.use({ bootSeen: false });

async function open(page: Page, tweak: (s: ReturnType<typeof newState>) => void = () => {}) {
  const state = newState({ signedIn: true });
  tweak(state);
  await mockApi(page, state);
  return state;
}

const check = (page: Page, id: string) => page.locator(`[data-check="${id}"]`);

test('shows the art, tagline, checks and footer with the plain label, then goes', async ({ page }) => {
  let release!: () => void;
  await open(page, (s) => (s.home.gate = new Promise<void>((r) => (release = r))));
  await page.goto('/');
  const screen = page.getByTestId('load-screen');
  await expect(page.getByRole('status', { name: 'Loading FlynnOS' })).toBeVisible();
  await expect(screen.getByTestId('boot-art')).toContainText('███████╗██╗  ██╗');
  await expect(screen).toContainText('E N T E R   T H E   G R I D');
  await expect(screen.locator('.foot')).toHaveText('tap or any key to skip');
  await expect(screen).toContainText('tap or any key to skip');
  // a held answer shows as pending, and the bar is not full
  await expect(check(page, 'digest')).toHaveAttribute('data-state', 'pending');
  await expect(check(page, 'digest')).toContainText('[ .. ]');
  await expect(screen.getByTestId('boot-bar')).not.toHaveAttribute('data-p', '100');
  release();
  // real answers: every check is ok, the bar is full, then it waits out 1.8 s and goes
  for (const id of ['session', 'api', 'digest', 'health', 'stream'])
    await expect(check(page, id)).toHaveAttribute('data-state', 'ok');
  await expect(screen.getByTestId('boot-bar')).toHaveAttribute('data-p', '100');
  await expect(screen).toHaveCount(0, { timeout: 5000 });
  await expect(page.getByRole('heading', { name: 'Since you last looked' })).toBeVisible();
});

test('stays at least 1.8 s even when every check is quick', async ({ page }) => {
  await open(page);
  const t0 = Date.now();
  await page.goto('/');
  await expect(page.getByTestId('load-screen')).toBeVisible();
  await expect(page.getByTestId('load-screen')).toHaveCount(0, { timeout: 5000 });
  expect(Date.now() - t0).toBeGreaterThanOrEqual(1800);
});

test('any tap skips it, and the Portal is already open behind it', async ({ page }) => {
  await open(page, (s) => (s.home.gate = new Promise<void>(() => {})));
  await page.goto('/');
  await expect(page.getByTestId('load-screen')).toBeVisible();
  await page.mouse.click(5, 5);
  await expect(page.getByTestId('load-screen')).toHaveCount(0);
  await expect(page.getByRole('main')).toBeVisible();
});

test('any key skips it', async ({ page }) => {
  await open(page, (s) => (s.home.gate = new Promise<void>(() => {})));
  await page.goto('/');
  await expect(page.getByTestId('load-screen')).toBeVisible();
  await page.keyboard.press('x');
  await expect(page.getByTestId('load-screen')).toHaveCount(0);
});

test('a failed check shows [fail] and the Portal still opens', async ({ page }) => {
  await open(page, (s) => (s.home.fail = true));
  await page.goto('/');
  await expect(check(page, 'digest')).toHaveAttribute('data-state', 'fail');
  await expect(check(page, 'digest')).toContainText('[fail]');
  await expect(check(page, 'health')).toContainText('[fail]');
  await expect(page.getByTestId('load-screen')).toHaveCount(0, { timeout: 5000 });
  await expect(page.getByRole('main')).toBeVisible();
});

test('signed out it never holds the sign-in page', async ({ page }) => {
  const state = newState({ signedIn: false });
  await mockApi(page, state);
  await page.goto('/');
  await expect(page.getByRole('button', { name: 'Sign in with a passkey' })).toBeVisible();
  await expect(page.getByTestId('load-screen')).toHaveCount(0, { timeout: 1500 });
});

test('it shows once per tab session', async ({ page }) => {
  await open(page);
  await page.goto('/');
  await expect(page.getByTestId('load-screen')).toHaveCount(0, { timeout: 5000 });
  await page.reload();
  await expect(page.getByRole('main')).toBeVisible();
  await expect(page.getByTestId('load-screen')).toHaveCount(0);
});

test('wide screens get the 63-column art, phones the small line', async ({ page }) => {
  let release!: () => void;
  await open(page, (s) => (s.home.gate = new Promise<void>((r) => (release = r))));
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/');
  await expect(page.getByTestId('boot-art')).toBeVisible();
  await expect(page.getByTestId('boot-small')).toBeHidden();
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(page.getByTestId('boot-art')).toBeHidden();
  await expect(page.getByTestId('boot-small')).toBeVisible();
  // nothing runs off the side of a phone
  const wide = await page.getByTestId('load-screen').evaluate((el) => el.scrollWidth > el.clientWidth);
  expect(wide).toBe(false);
  release();
});

test('the glow is on, and off under reduced motion', async ({ page }) => {
  const glow = (p: Page) =>
    p.locator('.art:visible').evaluate((el) => getComputedStyle(el).textShadow);
  await open(page, (s) => (s.home.gate = new Promise<void>(() => {})));
  await page.emulateMedia({ reducedMotion: 'no-preference' });
  await page.goto('/');
  await expect(page.locator('.art:visible')).toBeVisible();
  expect(await glow(page)).not.toBe('none');
  await page.emulateMedia({ reducedMotion: 'reduce' });
  expect(await glow(page)).toBe('none');
});

test('the 8 s cap shows the waiting checks as failed, then lets go', async ({ page }) => {
  test.setTimeout(40_000);
  await open(page, (s) => (s.home.gate = new Promise<void>(() => {})));
  await page.goto('/');
  await expect(check(page, 'digest')).toHaveAttribute('data-state', 'pending');
  await expect(check(page, 'digest')).toHaveAttribute('data-state', 'fail', { timeout: 15_000 });
  await expect(check(page, 'digest')).toContainText('no answer');
  await expect(page.getByTestId('load-screen')).toHaveCount(0, { timeout: 8000 });
});

test('a dead server fails the stream line at once, not at the cap', async ({ page }) => {
  await open(page);
  await page.route('**/auth/security', (r) => r.abort());
  await page.goto('/');
  await expect(check(page, 'stream')).toHaveAttribute('data-state', 'fail', { timeout: 4000 });
});
