import { expect, openShell, test } from './fixtures';

test('a shortcut still works while a tick box has the focus', async ({ page }) => {
  await openShell(page, '/');
  await page.evaluate(() => {
    const box = document.createElement('input');
    box.type = 'checkbox';
    document.querySelector('main')!.append(box);
    box.focus();
  });
  await page.keyboard.press('g');
  await page.keyboard.press('s');
  await expect(page).toHaveURL(/\/search$/);
});
