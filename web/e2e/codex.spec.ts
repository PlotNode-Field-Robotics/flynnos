import { expect, openShell, test } from './fixtures';

// The Codex landing (Codex C3, FT-1030): every article as a card, the search
// narrows them, "needs a look" counts unchecked pages, a card opens the page,
// and Back from the page returns to the landing. Synthetic data only.

const cards = (page: import('@playwright/test').Page) => page.getByTestId('codex-card');

test('the landing shows a card per article and a card opens the page', async ({ page }) => {
  await openShell(page, '/codex');
  await expect(page.getByRole('heading', { level: 1, name: 'Codex' })).toBeVisible();
  await expect(cards(page)).toHaveCount(1);
  await expect(cards(page).first()).toContainText('Synthetic generator manual notes');
  // no picture: a plain tile with the type, never a stand-in picture
  await expect(cards(page).first().locator('img')).toHaveCount(0);
  await expect(cards(page).first()).toContainText('Not checked');
  await expect(page.getByRole('button', { name: /1 not checked by you/ })).toBeVisible();
  await cards(page).first().click();
  await expect(page).toHaveURL(/\/i\/CDX-1$/);
  await page.goBack();
  await expect(page).toHaveURL(/\/codex$/);
});

test('words narrow the cards and Clear brings them back', async ({ page }) => {
  await openShell(page, '/codex');
  await expect(cards(page)).toHaveCount(1);
  await page.getByRole('searchbox', { name: 'Search the Codex' }).fill('nothing-like-this');
  await expect(page.getByRole('main')).toContainText('Nothing matches.');
  await page.getByRole('button', { name: 'Clear' }).click();
  await expect(cards(page)).toHaveCount(1);
});

test('an empty Codex says so', async ({ page }) => {
  await openShell(page, '/codex', { items: [] });
  await expect(page.getByRole('main')).toContainText('The Codex has no pages yet.');
});
