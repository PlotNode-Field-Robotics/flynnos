import { expect, openMenu, openShell, test } from './fixtures';

// FT-541: below 870 px the side menu is a drawer that slides out over the page
// from the top bar's menu button, and closes when a place is picked, on
// Escape, on the backdrop and with its own button.

test('opens from the menu button, closes on a pick, on Escape and on the backdrop', async ({ page }) => {
  await openShell(page);
  const drawer = page.getByRole('dialog', { name: 'Menu' });
  await expect(drawer).toBeHidden();
  // opening
  let nav = await openMenu(page);
  await expect(drawer).toBeVisible();
  await expect(page.getByRole('button', { name: 'Open menu' })).toHaveAttribute('aria-expanded', 'true');
  // a pick navigates and closes it
  await nav.getByRole('link', { name: 'Search', exact: true }).click();
  await expect(page).toHaveURL(/\/search$/);
  await expect(drawer).toBeHidden();
  // Escape closes it
  await openMenu(page);
  await page.keyboard.press('Escape');
  await expect(drawer).toBeHidden();
  // the backdrop (outside the panel) closes it
  nav = await openMenu(page);
  const box = await nav.boundingBox();
  const width = page.viewportSize()?.width ?? 0;
  expect((box?.width ?? 0) < width).toBe(true);
  await page.mouse.click(width - 10, 400);
  await expect(drawer).toBeHidden();
  // the close button inside closes it too
  await openMenu(page);
  await drawer.getByRole('button', { name: 'Close menu' }).click();
  await expect(drawer).toBeHidden();
});
