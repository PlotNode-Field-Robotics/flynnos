import { expect, openMenu, openShell, test } from './fixtures';

// FT-541: the side menu is reachable with the keyboard alone, with a visible
// focus ring. Chromium only: WebKit leaves links out of the Tab order unless a
// browser setting is on.

test('the menu is reachable by keyboard and the focus is visible', async ({ page }) => {
  await openShell(page);
  // the docked menu, or on a phone the drawer (it takes the focus when it opens)
  const nav = await openMenu(page);
  const tickets = nav.getByRole('link', { name: 'Tickets', exact: true });
  // Tab from the top of the page until the menu's Tickets entry has the focus
  for (let i = 0; i < 20; i++) {
    await page.keyboard.press('Tab');
    if (await tickets.evaluate((el) => el === document.activeElement)) break;
  }
  await expect(tickets).toBeFocused();
  const outline = await tickets.evaluate((el) => getComputedStyle(el).outlineStyle);
  expect(outline).not.toBe('none');
  await page.keyboard.press('Enter');
  await expect(page).toHaveURL(/\/views\?kind=task/);
  await expect((await openMenu(page)).getByRole('link', { name: 'Tickets', exact: true })).toHaveAttribute('aria-current', 'page');
});

test('edit mode from the keyboard: Done hands the focus back to the lock', async ({ page }) => {
  await openShell(page);
  const nav = await openMenu(page);
  await nav.getByRole('button', { name: 'Edit menu' }).focus();
  await page.keyboard.press('Enter');
  const done = nav.getByRole('button', { name: 'Done', exact: true });
  await done.focus();
  await page.keyboard.press('Enter');
  await expect(nav.getByRole('button', { name: 'Edit menu' })).toBeFocused();
});
