import { expect, openShell, test } from './fixtures';

// The Help screen against a mocked /api/v1/gem. All pages are synthetic; the
// real route and its refusals are tested in Rust (crates/flynnos-portal-api).

test('the list shows the pages grouped by kind', async ({ page }) => {
  await openShell(page, '/help');
  await expect(page.getByRole('heading', { name: 'Help', exact: true })).toBeVisible();
  await expect(page.getByTestId('help-count')).toHaveText('3 of 3 pages');
  await expect(page.getByRole('heading', { level: 2 })).toHaveText(['cli', 'mcp-tool', 'web-screen']);
  await expect(page.getByRole('link', { name: /demo run/ })).toContainText('Runs the synthetic demo');
});

test('the filter narrows the list and says when nothing matches', async ({ page }) => {
  await openShell(page, '/help');
  const box = page.getByRole('searchbox', { name: 'Filter' });
  await box.fill('sample');
  await expect(page.getByTestId('help-count')).toHaveText('1 of 3 pages');
  await expect(page.getByRole('link', { name: /sample/ })).toBeVisible();
  await expect(page.getByRole('link', { name: /demo run/ })).toHaveCount(0);
  await box.fill('zzz-nothing');
  await expect(page.getByText('No page matches that filter.')).toBeVisible();
});

test('a page opens as safe Markdown, in the address, and back returns to the list', async ({ page }) => {
  await openShell(page, '/help');
  await page.getByRole('link', { name: /demo run/ }).click();
  await expect(page).toHaveURL(/\/help\?p=cli\/demo-run$/);
  const body = page.getByTestId('help-body');
  await expect(body.locator('strong')).toHaveText('synthetic');
  await expect(body.locator('code')).toHaveText('--fast');
  await expect(body.locator('li')).toHaveCount(2);
  // markup in the text stays characters
  await expect(body.locator('script')).toHaveCount(0);
  await expect(body).toContainText('<script>');
  expect(await page.evaluate(() => (window as unknown as { __pwned?: number }).__pwned)).toBeUndefined();
  await page.getByRole('link', { name: 'All help pages' }).click();
  await expect(page.getByRole('heading', { name: 'Help', exact: true })).toBeVisible();
});

test('a page address that names nothing says so', async ({ page }) => {
  await openShell(page, '/help?p=cli/no-such-page');
  await expect(page.getByRole('heading', { name: 'No such page' })).toBeVisible();
});

test('Help is reachable from All screens', async ({ page }) => {
  await openShell(page, '/more');
  await page.getByRole('button', { name: /^Help/ }).click();
  await expect(page).toHaveURL(/\/help$/);
  await expect(page.getByTestId('help-count')).toBeVisible();
});
