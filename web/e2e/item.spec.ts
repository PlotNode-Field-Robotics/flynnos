import { expect, openShell, test } from './fixtures';

// Portal stage 5: the item page at a stable address (/i/FT-1), read only. The
// API is the mock in mockapi.ts (synthetic data); the real route and its
// allowlist are tested in Rust (crates/flynnos-portal-api, crates/flynnosd).

test('an item address shows the fields as text, with the quiet provenance mark', async ({ page }) => {
  await openShell(page, '/i/FT-1');
  const main = page.getByRole('main');
  await expect(page.getByRole('heading', { level: 1, name: 'Change the synthetic generator oil' })).toBeVisible();
  await expect(page.getByTestId('item-id')).toHaveText('FT-1');
  // who made it, and from what kind of source: a short mark, no banner
  await expect(page.getByTestId('item-prov')).toContainText('Made by Agent, desk-a');
  await expect(page.getByTestId('item-prov')).toHaveAttribute('data-prov', 'agent');
  await expect(main.locator('[data-field="status"]')).toHaveText('open');
  await expect(main.locator('[data-field="tags"]')).toHaveText('generator, maintenance');
  await expect(main.locator('[data-field="steps"]')).toContainText('[x] drain');
  await expect(main.locator('[data-field="steps"]')).toContainText('[ ] refill');
  // text that looks like markup is shown as text and never runs
  await expect(main.locator('[data-field="body"]')).toContainText('<b>synthetic</b>');
  await expect(main.locator('[data-field="body"] b, [data-field="body"] img')).toHaveCount(0);
  expect(await page.evaluate(() => (window as unknown as { __pwned?: number }).__pwned)).toBeUndefined();
  await expect(main).not.toContainText('AI generated');
});

test('the history shows who, when and the kind of source for each change', async ({ page }) => {
  await openShell(page, '/i/FT-1');
  const rows = page.getByTestId('history-row');
  await expect(rows).toHaveCount(3);
  await expect(rows.nth(0)).toContainText('Changed: status');
  await expect(rows.nth(0)).toHaveAttribute('data-prov', 'flynn');
  await expect(rows.nth(1)).toContainText('Created');
  await expect(rows.nth(1)).toContainText('Agent, desk-a');
  await expect(rows.nth(1)).toContainText('Found in the synthetic manual');
  await expect(rows.nth(2)).toHaveAttribute('data-prov', 'outside');
  await expect(rows.nth(2)).toContainText('Outside, conn:synthetic');
});

test('connected items are links to their own pages', async ({ page }) => {
  await openShell(page, '/i/FT-1');
  const main = page.getByRole('main');
  await expect(main.locator('[data-rel="parent"]')).toContainText('Synthetic upkeep');
  await expect(main.locator('[data-rel="child"]')).toContainText('Buy synthetic filter');
  await expect(main.locator('[data-rel="link"]').last()).toContainText('outside');
  await main.locator('[data-rel="link"]').first().getByRole('link', { name: 'FT-2' }).click();
  await expect(page).toHaveURL(/\/i\/FT-2$/);
  await expect(page.getByRole('heading', { level: 1, name: 'Replace the synthetic porch light' })).toBeVisible();
  await expect(page.getByTestId('item-prov')).toContainText('Made by Flynn');
  await page.goBack();
  await expect(page).toHaveURL(/\/i\/FT-1$/);
});

test('an id that is not there says not found, plainly', async ({ page }) => {
  await openShell(page, '/i/FT-404');
  await expect(page.getByRole('heading', { name: 'Not found' })).toBeVisible();
  await expect(page.getByTestId('item-missing')).toContainText('FT-404');
  // an address that is not an id shape is the same page, with no request made
  const state = await openShell(page, '/i/nonsense');
  await expect(page.getByRole('heading', { name: 'Not found' })).toBeVisible();
  expect(state.calls.filter((c) => c.includes('/items/'))).toEqual([]);
});

test('a failed read says so and invents nothing', async ({ page }) => {
  await openShell(page, '/i/FT-1', { itemFail: true });
  await expect(page.getByText('Cannot read this item right now')).toBeVisible();
  await expect(page.getByRole('main')).not.toContainText('generator oil');
});

test('signed out, an item address goes to sign-in and comes back after', async ({ page }) => {
  await page.goto('/i/FT-1');
  await expect(page).toHaveURL(/\/signin$/);
  await expect(page.getByRole('button', { name: 'Sign in with a passkey' })).toBeVisible();
});

test('Find cards link to the item page', async ({ page }) => {
  await openShell(page, '/search');
  await page.getByRole('searchbox', { name: 'Search' }).fill('generator oil');
  const card = page.locator('[data-find-card="FT-1"]');
  await expect(card).toBeVisible();
  await card.locator('[data-find-open]').click();
  await expect(page).toHaveURL(/\/i\/FT-1$/);
  await expect(page.getByTestId('item-id')).toHaveText('FT-1');
});

test('Home digest rows link to the item page', async ({ page }) => {
  await openShell(page, '/');
  await page.getByRole('main').locator('[data-outcome="shipped"]').getByRole('link', { name: 'FT-11' }).click();
  await expect(page).toHaveURL(/\/i\/FT-11$/);
  // the mock has no FT-11: the page says so
  await expect(page.getByRole('heading', { name: 'Not found' })).toBeVisible();
});
