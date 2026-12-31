import { expect, openShell, test } from './fixtures';

test('g then t goes to Tickets', async ({ page }) => {
  await openShell(page, '/');
  await page.keyboard.press('g');
  await page.keyboard.press('t');
  await expect(page).toHaveURL(/\/views\?kind=task$/);
});
