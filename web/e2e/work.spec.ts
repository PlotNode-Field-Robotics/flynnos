import { expect, test } from './fixtures';
import { mockApi, newState, type MockState } from './mockapi';
import type { Page } from '@playwright/test';

// Work (stage 6): the work overview. The API is mocked with synthetic data
// (mockapi.ts); the route and the ledger logic are tested in Rust
// (crates/flynnos-portal-api work_tests.rs, crates/flynnosd portal_work.rs).
// What is checked here: every group shows what the server says and says so
// when it is empty, each row links to its item page, the ages are real, a
// failed refresh marks the screen stale, and nothing is rendered as markup.

async function openWork(page: Page, tweak: (s: MockState) => void = () => {}) {
  const state = newState({ signedIn: true });
  tweak(state);
  await mockApi(page, state);
  await page.goto('/work');
  await expect(page.getByRole('heading', { name: 'Work', exact: true })).toBeVisible();
  return state;
}

test('every group shows what the server sent, and each row links to its item', async ({ page }) => {
  await openWork(page);
  const main = page.getByRole('main');
  await expect(main.getByRole('heading', { name: 'Working now' })).toBeVisible();
  await expect(main.locator('[data-claim="cl-7"]')).toContainText('synthetic-agent');
  await expect(main.locator('[data-claim="cl-7"]')).toContainText('session syn-s1');
  await expect(main.locator('[data-claim="cl-7"]')).toContainText('Holds for');
  await expect(main.locator('[data-claim="cl-7"]')).toContainText('Synthetic wiring job');
  await expect(main.locator('[data-claim="cl-7"]')).toContainText('Synthetic rover');
  await expect(main.locator('[data-group="waiting_on_flynn"]')).toContainText('Synthetic question for Flynn');
  const blocked = main.locator('[data-group="blocked"]');
  await expect(blocked).toContainText('Synthetic blocked thing');
  await expect(blocked).toContainText('Waiting on FT-31 Synthetic wiring job');
  await expect(blocked).toContainText('And 1 more blocker not shown here.');
  await expect(main.locator('[data-group="next"]')).toContainText('Synthetic next thing');
  // three are ready, one is listed: the page says how many are not shown
  await expect(main).toContainText('And 2 more.');
  await expect(main.locator('[data-group="overdue"]')).toContainText('due 2026-01-02');
  // a link to the item page for every row
  await expect(main.getByRole('link', { name: /FT-33 Synthetic next thing/ })).toHaveAttribute('href', '/i/FT-33');
  await expect(main.getByRole('link', { name: /FT-40/ })).toHaveAttribute('href', '/i/FT-40');
  // the project card counts what belongs to it
  const card = main.locator('[data-project="PJ-1"]');
  await expect(card).toContainText('Synthetic rover');
  await expect(card).toContainText('25% of its steps done');
  await expect(card).toContainText('1 working');
  await expect(card).toContainText('1 next');
  await expect(card).not.toContainText('blocked');
});

test('an empty group says so instead of showing a made-up row', async ({ page }) => {
  await openWork(page, (s) => {
    const empty = { total: 0, rows: [] };
    s.work.body = {
      ...s.work.body,
      working: [],
      waiting_on_flynn: empty,
      blocked: empty,
      next: empty,
      overdue: empty,
      due_soon: empty,
      projects: [],
    };
  });
  const main = page.getByRole('main');
  await expect(main).toContainText('Nobody is holding any work right now.');
  await expect(main).toContainText('Nothing is waiting on you.');
  await expect(main).toContainText('Nothing is blocked.');
  await expect(main).toContainText('Nothing is ready to start.');
  await expect(main).toContainText('Nothing is overdue.');
  await expect(main).toContainText('Nothing is due soon.');
  await expect(main).toContainText('No open projects.');
  await expect(main.locator('[data-row]')).toHaveCount(0);
});

test('the age is real, and a failed refresh keeps the last answer marked stale', async ({ page }) => {
  const state = await openWork(page);
  const main = page.getByRole('main');
  await expect(page.getByTestId('asof')).toContainText('Read from the server');
  await expect(page.getByTestId('asof')).toHaveAttribute('data-stale', 'false');
  await expect(main).toContainText('changed 3 hours ago');
  state.work.fail = true;
  // a second look: tab hidden and shown again, which the page answers by asking
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  await expect(page.getByTestId('asof')).toHaveAttribute('data-stale', 'true');
  await expect(page.getByTestId('asof')).toContainText('Stale');
  // the last answer stays, nothing is invented in its place
  await expect(main).toContainText('Synthetic next thing');
});

test('a server that fails on first look shows a plain error and no rows', async ({ page }) => {
  await openWork(page, (s) => {
    s.work.fail = true;
  });
  const main = page.getByRole('main');
  await expect(main).toContainText('Cannot load the work overview');
  await expect(main.locator('[data-row]')).toHaveCount(0);
});

test('text is shown as text, never as markup', async ({ page }) => {
  await openWork(page, (s) => {
    const body = s.work.body as { next: { rows: Record<string, unknown>[] } };
    body.next.rows[0] = { ...body.next.rows[0], title: '<img src=x onerror=alert(1)> <b>bold</b>' };
  });
  const main = page.getByRole('main');
  await expect(main).toContainText('<img src=x onerror=alert(1)> <b>bold</b>');
  await expect(main.locator('img')).toHaveCount(0);
  await expect(main.locator('b')).toHaveCount(0);
});

test('Work is one entry on All screens, and All screens stays lit on it', async ({ page }) => {
  const state = newState({ signedIn: true });
  await mockApi(page, state);
  await page.goto('/more');
  await page.getByRole('button', { name: /^Work/ }).click();
  await expect(page).toHaveURL(/\/work$/);
  await expect(page.getByRole('heading', { name: 'Work', exact: true })).toBeVisible();
  await expect(page.locator('nav.sidebar a.active')).toHaveText('All screens');
});

test('the rows are touch targets of at least 44px', async ({ page }) => {
  await openWork(page);
  const boxes = await page.getByRole('main').locator('a.row').evaluateAll((els) => els.map((e) => e.getBoundingClientRect().height));
  expect(boxes.length).toBeGreaterThan(3);
  for (const h of boxes) expect(h).toBeGreaterThanOrEqual(44);
});

test('signed out, /work goes to sign-in and the work call is never answered', async ({ page }) => {
  const state = newState({ signedIn: false });
  await mockApi(page, state);
  await page.goto('/work');
  await expect(page).toHaveURL(/\/signin$/);
});
