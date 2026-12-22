import type { Page, Route } from '@playwright/test';
import { expect, openShell, test } from './fixtures';

// A deploy restarts the server: the change stream and the session check answer
// 502 for a while (FT-1523). The app must stay as it is, say it is
// reconnecting, and come back by itself. A screen whose code does not load
// says so (FT-1635). All data is synthetic.

const FAST = { eventsRetryMs: 100 };
const changed = (seq: number) => `id: ${seq}\nevent: changed\ndata: ${JSON.stringify({ kind: 'FT', id: 'FT-1', seq })}\n\n`;
const isEvents = (url: URL) => url.pathname === '/events';
const isSession = (url: URL) => url.pathname === '/api/v1/auth/security';
const badGateway = (route: Route) => route.fulfill({ status: 502, body: 'Bad Gateway' });
const banner = (page: Page) => page.getByText('Reconnecting to the server');

test('a server restart keeps the app and what was typed, then reconnects where it left off', async ({ page }) => {
  const first = page.waitForRequest((r) => isEvents(new URL(r.url())));
  const state = await openShell(page, '/capture', FAST);
  // nothing seen yet: the server is asked for its place (it answers `resync`)
  expect(new URL((await first).url()).searchParams.get('after')).toBe('0');
  const box = page.getByRole('textbox', { name: 'Capture a thought' });
  await box.fill('synthetic half-typed thought');
  state.events.push(changed(7));
  await expect.poll(() => state.events.length).toBe(0);
  // the browser asks again only after it has read that answer to its end
  await page.waitForRequest((r) => isEvents(new URL(r.url())));

  await page.route(isSession, badGateway);
  await page.route(isEvents, badGateway);
  await expect(banner(page)).toBeVisible();
  await expect(box).toHaveValue('synthetic half-typed thought');
  await expect(page).toHaveURL(/\/capture$/);

  const syncs = state.calls.filter((c) => c === 'GET /index').length;
  const resumed = page.waitForRequest((r) => {
    const url = new URL(r.url());
    return isEvents(url) && url.searchParams.get('after') === '7';
  });
  await page.unroute(isEvents);
  await page.unroute(isSession);
  await resumed;
  await expect(banner(page)).toHaveCount(0);
  await expect.poll(() => state.calls.filter((c) => c === 'GET /index').length).toBeGreaterThan(syncs);
  await expect(box).toHaveValue('synthetic half-typed thought');
});

test('a 401 on the change stream still goes to sign-in', async ({ page }) => {
  const state = await openShell(page, '/capture', FAST);
  state.signedIn = false;
  await expect(page).toHaveURL(/\/signin$/);
  await expect(page.getByRole('button', { name: 'Sign in with a passkey' })).toBeVisible();
});

test('a screen whose code cannot be loaded says so and offers Reload', async ({ page }) => {
  await page.route(/\/_app\/Help-[^/]*\.js$/, (route) => route.abort());
  await openShell(page, '/help');
  await expect(page.getByRole('heading', { name: 'Could not load this screen' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Reload' })).toBeVisible();
});
