import { expect, openShell, test } from './fixtures';

// FT-455: the keyboard shortcuts stay as a desktop extra (the phone check is
// touch.phone.spec.ts). Runs at the desktop viewport only.

test('on a desktop the shortcuts still work as an extra', async ({ page }) => {
  await openShell(page, '/');
  await page.keyboard.press('Control+k');
  await expect(page.getByRole('dialog', { name: 'Commands' })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog', { name: 'Commands' })).toBeHidden();
  await page.keyboard.press('g');
  await page.keyboard.press('s');
  await expect(page).toHaveURL(/\/search$/);
  // a plain key typed into a field is not a shortcut
  const find = page.getByRole('searchbox', { name: 'Find a command' });
  await expect(async () => {
    await page.keyboard.press('Control+k');
    await expect(find).toBeVisible({ timeout: 1000 });
  }).toPass();
  await find.focus();
  await page.keyboard.type('gm');
  await expect(find).toHaveValue('gm');
  await expect(page).toHaveURL(/\/search$/);
});
