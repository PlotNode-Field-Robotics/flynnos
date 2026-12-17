import type { Page } from '@playwright/test';
import { expect, openShell, test } from './fixtures';
import { mockApi, newState, type MockState } from './mockapi';

// "Show me" (FT-283): Claude puts an existing page on Flynn's open tab. The
// server sends a `show` event on the change stream; here the stream is the
// mock in mockapi.ts, which sends the frames a test queues and then ends, so
// the browser asks again (every 100 ms: `retry`). The allowlist itself is
// tested in followAllowed.chromium.spec.ts and in Rust (show_tests.rs). All
// data is synthetic.
//
// FT-541 audit: there is no "Following Claude" box on every screen any more.
// A small pointer sits in the top bar only while a show is in play on this tab
// (the page Claude put here, or an offer); it opens a panel with what Claude
// showed, Open and Not now for an offer, and Stop following. Settings turns
// following back on. These tests used to read the box; they read the pointer,
// its panel and its polite live line now, and check the same behaviour.

const show = (path: string, label: string, seq: number) => `event: show\ndata: ${JSON.stringify({ path, label, seq })}\n\n`;
const raw = (data: string) => `event: show\ndata: ${data}\n\n`;

const HOME = /^https?:\/\/[^/]+\/$/;
const FAST = { eventsRetryMs: 100 };

const mark = (page: Page) => page.getByTestId('follow-mark');
const said = (page: Page) => page.getByTestId('follow-said');
const panel = (page: Page) => page.getByRole('region', { name: 'Following Claude' });

/** Open the pointer's panel. */
async function openPanel(page: Page) {
  await mark(page).click();
  await expect(panel(page)).toBeVisible();
  return panel(page);
}

/**
 * Wait until the stream has carried every queued frame and the browser has
 * read that answer to its end: it only asks again after that, so any later
 * request means the frames were handled. For "nothing happened" checks.
 */
async function delivered(page: Page, state: MockState) {
  await expect.poll(() => state.events.length).toBe(0);
  await page.waitForRequest((r) => new URL(r.url()).pathname === '/events');
}

test('no "Following Claude" box on any screen; no pointer until Claude shows something', async ({ page }) => {
  await openShell(page, '/', FAST);
  for (const path of ['/', '/views?kind=task', '/settings', '/search']) {
    await page.goto(path);
    await expect(page.getByRole('main')).toBeVisible();
    await expect(page.getByText('Following Claude', { exact: true })).toHaveCount(0);
    await expect(page.getByRole('button', { name: 'Pause', exact: true })).toHaveCount(0);
    await expect(mark(page)).toHaveCount(0);
  }
  // following is on all the same
  await expect(said(page)).toHaveAttribute('data-follows', 'here');
});

test('a show puts the page on the tab, says so in the top bar, and Back returns to where Flynn was', async ({ page }) => {
  const state = await openShell(page, '/', FAST);
  state.events.push(show('/i/FT-1', 'Pump A history', 1));
  await expect(page).toHaveURL(/\/i\/FT-1$/);
  await expect(page.getByRole('heading', { level: 1, name: 'Change the synthetic generator oil' })).toBeVisible();
  await expect(said(page)).toHaveText('Claude showed you: Pump A history');
  // the pointer sits in the top bar, small, and opens what Claude showed
  const bar = page.locator('header.topbar');
  await expect(bar.getByTestId('follow-mark')).toBeVisible();
  const box = await mark(page).boundingBox();
  expect(Math.round(box?.height ?? 0)).toBeLessThanOrEqual(44);
  await expect(await openPanel(page)).toContainText('Claude showed you: Pump A history');
  await page.keyboard.press('Escape');
  await expect(panel(page)).toBeHidden();
  // a step, not a redirect
  await page.goBack();
  await expect(page).toHaveURL(HOME);
  await expect(page.getByRole('heading', { level: 1, name: 'Home' })).toBeVisible();
  await expect(mark(page)).toHaveCount(0);
  await expect(said(page)).toHaveText('');
});

test('the label is shown as text, never as markup', async ({ page }) => {
  const state = await openShell(page, '/', FAST);
  state.events.push(show('/github', '<img src=x onerror="window.__pwned=1"> Pump‮  A\u0007', 1));
  await expect(page).toHaveURL(/\/github$/);
  await expect(said(page)).toContainText('Claude showed you: <img src=x onerror="window.__pwned=1"> Pump A');
  const p = await openPanel(page);
  await expect(p).toContainText('<img src=x onerror="window.__pwned=1"> Pump A');
  await expect(p.locator('img')).toHaveCount(0);
  expect(await page.evaluate(() => (window as unknown as { __pwned?: number }).__pwned)).toBeUndefined();
});

test('a show with no label names the page', async ({ page }) => {
  const state = await openShell(page, '/', FAST);
  state.events.push(show('/i/FT-1', '', 1));
  await expect(page).toHaveURL(/\/i\/FT-1$/);
  await expect(said(page)).toContainText('Claude showed you: FT-1');
});

test('Stop following holds on this device until Settings turns it back on', async ({ page }) => {
  const state = await openShell(page, '/', FAST);
  state.events.push(show('/github', 'Open pull requests', 1));
  await expect(page).toHaveURL(/\/github$/);
  await (await openPanel(page)).getByRole('button', { name: 'Stop following', exact: true }).click();
  await expect(mark(page)).toHaveCount(0);
  await expect(said(page)).toHaveAttribute('data-follows', 'off');
  await page.goto('/');
  state.events.push(show('/github', 'Open pull requests', 2));
  await delivered(page, state);
  await expect(page).toHaveURL(HOME);
  await expect(mark(page)).toHaveCount(0);
  // kept on this device
  await page.reload();
  await expect(said(page)).toHaveAttribute('data-follows', 'off');
  state.events.push(show('/github', 'Open pull requests', 3));
  await delivered(page, state);
  await expect(page).toHaveURL(HOME);
  // Settings has the switch
  await page.goto('/settings');
  const sw = page.getByTestId('follow-switch');
  await expect(sw).toHaveAttribute('aria-pressed', 'false');
  await expect(sw).toContainText('Off');
  await sw.click();
  await expect(sw).toHaveAttribute('aria-pressed', 'true');
  await expect(sw).toContainText('On');
  await page.goto('/');
  state.events.push(show('/github', 'Open pull requests', 4));
  await expect(page).toHaveURL(/\/github$/);
  await expect(said(page)).toHaveText('Claude showed you: Open pull requests');
});

test('only pages on the list move the tab: approval, security, elsewhere and garbage do not', async ({ page }) => {
  const state = await openShell(page, '/', FAST);
  const steps = await page.evaluate(() => history.length);
  state.events.push(
    show('/approve/pl-3', 'Approve this', 1),
    show('/approval/ok?id=7', 'Approve this', 2),
    show('/security', 'Your passkeys', 3),
    show('/signin', 'Sign in again', 4),
    show('https://evil.example/', 'Elsewhere', 5),
    show('//evil.example/search', 'Elsewhere', 6),
    show('/views?sheet=install', 'Install', 7),
    show('/i/FT-1#x', 'Pump A', 8),
    raw('not json'),
    raw(JSON.stringify({ path: '/github' })),
    raw(JSON.stringify({ path: '/github', seq: -1 })),
    raw(JSON.stringify({ path: '/github', seq: '9' })),
    raw(JSON.stringify([])),
  );
  await delivered(page, state);
  await expect(page).toHaveURL(HOME);
  expect(await page.evaluate(() => history.length)).toBe(steps);
  await expect(mark(page)).toHaveCount(0);
  // the stream still works: a good show after the bad ones moves the tab
  state.events.push(show('/github', 'Open pull requests', 10));
  await expect(page).toHaveURL(/\/github$/);
});

test('typed text holds the tab still: the pointer offers Open, and Not now drops it', async ({ page }) => {
  const state = await openShell(page, '/capture', FAST);
  const box = page.getByRole('textbox', { name: 'Capture a thought' });
  await box.fill('Synthetic half thought');
  await box.blur();
  state.events.push(show('/i/FT-1', 'Pump A history', 1));
  await expect(said(page)).toHaveText('Claude showed you Pump A history');
  await expect(page.getByRole('button', { name: 'Claude offers a page' })).toBeVisible();
  await expect(page).toHaveURL(/\/capture$/);
  await expect(box).toHaveValue('Synthetic half thought');
  await (await openPanel(page)).getByRole('button', { name: 'Not now', exact: true }).click();
  await expect(mark(page)).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Open', exact: true })).toHaveCount(0);
  await expect(box).toHaveValue('Synthetic half thought');
  // the next show is offered again; Open is Flynn's own step
  state.events.push(show('/i/FT-1', 'Pump A history', 2));
  await (await openPanel(page)).getByRole('button', { name: 'Open', exact: true }).click();
  await expect(page).toHaveURL(/\/i\/FT-1$/);
  await expect(page.getByRole('heading', { level: 1, name: 'Change the synthetic generator oil' })).toBeVisible();
  await expect(said(page)).toHaveText('Claude showed you: Pump A history');
  await page.goBack();
  await expect(page).toHaveURL(/\/capture$/);
});

test('a page Flynn must not be moved from shows nothing and does not move', async ({ page }) => {
  const state = await openShell(page, '/security', FAST);
  await expect(page.getByRole('heading', { level: 1, name: 'Security' })).toBeVisible();
  state.events.push(show('/github', 'Open pull requests', 1));
  await delivered(page, state);
  await expect(mark(page)).toHaveCount(0);
  await expect(said(page)).toHaveText('');
  await expect(page).toHaveURL(/\/security$/);
});

test('a show of the page already open says so and adds no step', async ({ page }) => {
  const state = await openShell(page, '/github', FAST);
  const steps = await page.evaluate(() => history.length);
  state.events.push(show('/github', 'Open pull requests', 1));
  await expect(said(page)).toHaveText('Claude showed you: Open pull requests');
  await expect(mark(page)).toBeVisible();
  await expect(page).toHaveURL(/\/github$/);
  expect(await page.evaluate(() => history.length)).toBe(steps);
});

test('one show moves the tab once, even when the stream sends it again', async ({ page }) => {
  const state = await openShell(page, '/', FAST);
  state.events.push(show('/github', 'Open pull requests', 7));
  await expect(page).toHaveURL(/\/github$/);
  await page.goBack();
  await expect(page).toHaveURL(HOME);
  // a stream that reconnects gets the last show again: it is not followed again
  state.events.push(show('/github', 'Open pull requests', 7));
  await delivered(page, state);
  await expect(page).toHaveURL(HOME);
  // nor after a reload: the device remembers it
  await page.reload();
  await expect(said(page)).toHaveAttribute('data-follows', 'here');
  state.events.push(show('/github', 'Open pull requests', 7));
  await delivered(page, state);
  await expect(page).toHaveURL(HOME);
  // a new show still moves it
  state.events.push(show('/github', 'Open pull requests', 8));
  await expect(page).toHaveURL(/\/github$/);
});

test('a show from Views to another view redraws it, and Back draws the first again', async ({ page }) => {
  const state = await openShell(page, '/views', FAST);
  await expect(page.getByRole('table', { name: 'Tasks, table' })).toBeVisible();
  state.events.push(show('/views?kind=article', 'Manual notes', 1));
  await expect(page.getByRole('list', { name: 'Codex articles, list' })).toBeVisible();
  await expect(page).toHaveURL(/kind=article/);
  await expect(said(page)).toHaveText('Claude showed you: Manual notes');
  await page.goBack();
  await expect(page.getByRole('table', { name: 'Tasks, table' })).toBeVisible();
  await expect(page).not.toHaveURL(/kind=article/);
});

test('with two tabs open, only the one Flynn used last follows', async ({ page, context }) => {
  const first = await openShell(page, '/', FAST);
  const tab = await context.newPage();
  const second = await openShell(tab, '/', FAST);
  // Flynn goes back to the first tab
  await page.getByRole('heading', { level: 1, name: 'Home' }).click();
  await expect(said(tab)).toHaveAttribute('data-follows', 'other');
  await expect(said(page)).toHaveAttribute('data-follows', 'here');
  // the server sends a show to every open stream
  first.events.push(show('/github', 'Open pull requests', 1));
  second.events.push(show('/github', 'Open pull requests', 1));
  await expect(page).toHaveURL(/\/github$/);
  await delivered(tab, second);
  await expect(tab).toHaveURL(HOME);
});

test('signed out there is no pointer and nothing to follow', async ({ page }) => {
  await mockApi(page, newState(FAST));
  await page.goto('/');
  await expect(page).toHaveURL(/\/signin$/);
  await expect(mark(page)).toHaveCount(0);
  await expect(said(page)).toHaveCount(0);
});
