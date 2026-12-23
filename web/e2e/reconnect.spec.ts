import type { Page, Route } from '@playwright/test';
import { expect, openShell, test } from './fixtures';

// A deploy restarts the server: the change stream and the session check answer
// 502 for a while (FT-1523). The app must stay as it is, say it is
// reconnecting, and come back by itself. A screen whose code does not load
// says so (FT-1635). A stream that is dead but looks open, and one the browser
// is still retrying, are not shown as live (FT-1710). All data is synthetic.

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

/**
 * An EventSource the test controls: it opens at once and then says nothing,
 * like a connection that died without telling anyone. After `__dead` is set, a
 * new one never opens and the old one still says it is open.
 */
async function silentStreams(page: Page) {
  await page.addInitScript(() => {
    const w = window as unknown as { __dead: boolean; __refuse: number; __streams: { url: string; readyState: number }[] };
    w.__dead = false;
    w.__refuse = 0;
    w.__streams = [];
    class SilentStream extends EventTarget {
      static readonly CONNECTING = 0;
      static readonly OPEN = 1;
      static readonly CLOSED = 2;
      readyState = 0;
      constructor(readonly url: string) {
        super();
        w.__streams.push(this);
        if (w.__refuse > 0) {
          // an answer that is not a stream (429): the browser gives up on it
          w.__refuse -= 1;
          queueMicrotask(() => {
            this.readyState = 2;
            this.dispatchEvent(new Event('error'));
          });
        } else if (!w.__dead) {
          queueMicrotask(() => {
            this.readyState = 1;
            this.dispatchEvent(new Event('open'));
          });
        }
      }
      close() {
        this.readyState = 2;
      }
    }
    window.EventSource = SilentStream as unknown as typeof EventSource;
  });
}
const streams = (page: Page) =>
  page.evaluate(() => (window as unknown as { __streams: { readyState: number }[] }).__streams.map((s) => s.readyState));
const die = (page: Page) => page.evaluate(() => void ((window as unknown as { __dead: boolean }).__dead = true));

test('a quiet stream that still answers is checked without any notice on screen', async ({ page }) => {
  await page.clock.install();
  await silentStreams(page);
  const state = await openShell(page, '/capture');
  await expect.poll(() => streams(page)).toEqual([1]);
  await expect.poll(() => state.calls.filter((c) => c === 'GET /index').length).toBeGreaterThan(0);
  const syncs = state.calls.filter((c) => c === 'GET /index').length;
  await page.clock.fastForward(61_000);
  await expect.poll(() => streams(page)).toEqual([2, 1]);
  await page.clock.fastForward(11_000);
  await expect(banner(page)).toHaveCount(0);
  expect(state.calls.filter((c) => c === 'GET /index').length).toBe(syncs);
});

test('a stream that is dead but still open shows the banner, and Home stops saying reachable', async ({ page }) => {
  await page.clock.install();
  await silentStreams(page);
  await openShell(page, '/');
  await expect.poll(() => streams(page)).toEqual([1]);
  await expect(page.getByText('Answering', { exact: true })).toBeVisible();
  await die(page);
  // the network is gone: the session check gets no answer either
  await page.route(isSession, () => {});
  await page.clock.fastForward(61_000);
  await expect.poll(async () => (await streams(page)).length).toBe(2);
  await page.clock.fastForward(31_000);
  await expect(banner(page)).toBeVisible();
  await expect(page.getByText('Not reachable', { exact: true }).first()).toBeVisible();
  await expect(page.getByText('Answering', { exact: true })).toHaveCount(0);
});

test('a check that is refused once is tried again without any notice', async ({ page }) => {
  await page.clock.install();
  await silentStreams(page);
  await openShell(page, '/');
  await expect.poll(() => streams(page)).toEqual([1]);
  await expect(page.getByText('Answering', { exact: true })).toBeVisible();
  // remembers a notice that showed even for a moment
  await page.evaluate(() => {
    const w = window as unknown as { __refuse: number; __warned: boolean };
    w.__warned = false;
    new MutationObserver(() => {
      if (/Reconnecting to the server|Not reachable/.test(document.body.textContent ?? '')) w.__warned = true;
    }).observe(document.body, { subtree: true, childList: true, characterData: true });
    w.__refuse = 1;
  });
  await page.clock.fastForward(61_000);
  await expect.poll(() => streams(page)).toEqual([2, 2]);
  await page.clock.fastForward(6_000);
  await expect.poll(() => streams(page)).toEqual([2, 2, 1]);
  await page.clock.fastForward(31_000);
  expect(await page.evaluate(() => (window as unknown as { __warned: boolean }).__warned)).toBe(false);
  await expect(page.getByText('Answering', { exact: true })).toBeVisible();
});

test('coming back to the app checks a stream that says it is open', async ({ page }) => {
  await page.clock.install();
  await silentStreams(page);
  await openShell(page, '/capture');
  await expect.poll(() => streams(page)).toEqual([1]);
  await die(page);
  await page.clock.fastForward(11_000);
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  await expect.poll(async () => (await streams(page)).length).toBe(2);
  await page.clock.fastForward(31_000);
  await expect(banner(page)).toBeVisible();
});

test('the banner shows while the browser itself is retrying', async ({ page }) => {
  await page.clock.install();
  const state = await openShell(page, '/capture', FAST);
  state.events.push(changed(7));
  await expect.poll(() => state.events.length).toBe(0);
  // asked again: that answer, with its short retry wait, has been read
  await page.waitForRequest((r) => isEvents(new URL(r.url())));
  await expect(banner(page)).toHaveCount(0);

  // no answer at all (not a 502): the browser keeps trying by itself
  await page.route(isSession, (route) => route.abort());
  const refused = page.waitForEvent('requestfailed', (r) => isEvents(new URL(r.url())));
  await page.route(isEvents, (route) => route.abort());
  await refused;
  await expect
    .poll(async () => {
      await page.clock.fastForward(11_000);
      return banner(page).count();
    })
    .toBe(1);

  await page.unroute(isEvents);
  await page.unroute(isSession);
  // a real wait: the next try opens and the banner goes
  await expect(banner(page)).toHaveCount(0);
});
