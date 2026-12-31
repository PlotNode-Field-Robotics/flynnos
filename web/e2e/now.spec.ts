import { expect, test } from './fixtures';
import { mockApi, newState } from './mockapi';
import type { Page } from '@playwright/test';

// Now: who is doing what and what is stuck. The route is mocked here with
// synthetic data; the route and what it leaves out are tested in Rust
// (crates/flynnos-portal-api now_tests.rs, crates/flynnosd portal_now.rs).

const HOUR = 3_600_000;

function board() {
  const at = Date.now();
  return {
    waiting_on_you: { count: 1, frees: 3, rows: [{ item: 'FT-40', title: 'Synthetic choice to make', frees: 3 }] },
    rows: [
      {
        session: 's-1',
        work: 'CP-1',
        item: 'FT-31',
        title: 'Synthetic wiring job',
        role: 'builder',
        model: 'synthetic-model' as string | null,
        state: 'doing',
        wait: { on: 'ci', ref: 'PR 7', then: 'merge it', since_ms: at - 2 * HOUR, met: false } as object | null,
        red: false,
        last_write_ms: at - HOUR,
        holds: ['FT-31'],
      },
      {
        session: 's-2',
        work: 'CP-2',
        item: 'FT-32',
        title: 'Synthetic stuck thing with a_very_long_unbroken_name_that_has_to_wrap_on_a_phone_screen_somewhere',
        role: 'research',
        model: null,
        state: 'idle',
        wait: null,
        red: true,
        last_write_ms: at - 3 * HOUR,
        holds: [],
      },
    ],
    at_ms: at,
  };
}

/** Sign in, mock the board, open /now. Set `down` on the answer for no connection. */
async function openNow(page: Page, body: unknown = board()) {
  const server = { down: false };
  await mockApi(page, newState({ signedIn: true }));
  // registered after mockApi, so this answers before it
  await page.route('**/api/v1/now', (route) => (server.down ? route.abort() : route.fulfill({ json: body })));
  await page.goto('/now');
  await expect(page.getByRole('heading', { name: 'Now', exact: true })).toBeVisible();
  return server;
}

const lookAgain = (page: Page) => page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));

test('what waits on you comes first, and a stuck row is red and on top', async ({ page }) => {
  await openNow(page);
  const main = page.getByRole('main');
  await expect(main.getByRole('heading', { name: 'Waiting on you: 1' })).toBeVisible();
  await expect(main).toContainText('Your answers free 3 tickets.');
  await expect(main.locator('[data-ask="FT-40"]')).toContainText('Frees 3 tickets');
  const rows = main.locator('[data-row]');
  await expect(rows).toHaveCount(2);
  await expect(rows.first()).toHaveAttribute('data-red', 'true');
  // regression_2022_stuck_says_what_is_known
  await expect(rows.first()).toContainText('No news for 3 hours');
  await expect(rows.first()).not.toContainText('Waiting on nothing');
  await expect(rows.first()).not.toContainText('idle');
  await expect(rows.nth(1)).toHaveAttribute('data-red', 'false');
  await expect(rows.nth(1)).toContainText('Waiting on tests (PR 7), since 2 hours ago');
  await expect(rows.nth(1)).toContainText('Then: merge it');
  await expect(rows.nth(1)).toContainText('builder · synthetic-model');
  await expect(main.getByRole('link', { name: /FT-31 Synthetic wiring job/ })).toHaveAttribute('href', '/i/FT-31');
});

test('a wait that is already met says so', async ({ page }) => {
  const b = board();
  b.rows[0]!.wait = { on: 'merge', ref: 'PR 7', then: 'deploy it', since_ms: b.at_ms - HOUR, met: true };
  b.rows[0]!.red = true;
  await openNow(page, b);
  await expect(page.locator('[data-row="FT-31"]')).toContainText('that is done, ready to go on');
});

test('an empty board says so instead of showing a made-up row', async ({ page }) => {
  await openNow(page, { waiting_on_you: { count: 0, frees: 0, rows: [] }, rows: [], at_ms: Date.now() });
  const main = page.getByRole('main');
  await expect(main).toContainText('Nothing is waiting on you.');
  await expect(main).toContainText('Nobody is working right now.');
  await expect(main.locator('[data-row], [data-ask]')).toHaveCount(0);
});

test('offline after a good load keeps the last answer, marked stale', async ({ page }) => {
  const server = await openNow(page);
  await expect(page.getByTestId('asof')).toHaveAttribute('data-stale', 'false');
  server.down = true;
  await lookAgain(page);
  await expect(page.getByTestId('asof')).toHaveAttribute('data-stale', 'true');
  await expect(page.getByTestId('asof')).toContainText('Stale');
  await expect(page.getByRole('main')).toContainText('Synthetic wiring job');
});

test('offline on the first look shows a plain error and no rows', async ({ page }) => {
  await mockApi(page, newState({ signedIn: true }));
  await page.route('**/api/v1/now', (route) => route.abort());
  await page.goto('/now');
  const main = page.getByRole('main');
  await expect(main).toContainText('Cannot load what is happening now');
  await expect(main.locator('[data-row]')).toHaveCount(0);
});

test('at phone width nothing runs off the side and rows are touch targets', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await openNow(page);
  await expect(page.locator('[data-row]')).toHaveCount(2);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
  const boxes = await page.getByRole('main').locator('a.row').evaluateAll((els) => els.map((e) => e.getBoundingClientRect()));
  for (const b of boxes) {
    expect(b.height).toBeGreaterThanOrEqual(44);
    expect(b.right).toBeLessThanOrEqual(390);
  }
});

test('Home, not Now, is what the Portal opens to', async ({ page }) => {
  await mockApi(page, newState({ signedIn: true }));
  await page.goto('/');
  await expect(page.getByRole('main')).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Now', exact: true })).toHaveCount(0);
  await expect(page).not.toHaveURL(/\/now$/);
});

test('Now opens from All screens', async ({ page }) => {
  await mockApi(page, newState({ signedIn: true }));
  await page.route('**/api/v1/now', (route) => route.fulfill({ json: board() }));
  await page.goto('/more');
  await page.locator('[data-screen="now"]').click();
  await expect(page).toHaveURL(/\/now$/);
  await expect(page.getByRole('heading', { name: 'Now', exact: true })).toBeVisible();
});

test('regression_2010_no_filler: a row that names no role or model says no "A session"', async ({ page }) => {
  const b = board();
  for (const r of b.rows) Object.assign(r, { role: null, model: null, state: null, wait: null, red: true, last_write_ms: null, holds: [], session: null });
  await openNow(page, b);
  const main = page.getByRole('main');
  await expect(main.locator('[data-row]')).toHaveCount(2);
  await expect(main).not.toContainText('A session');
});
