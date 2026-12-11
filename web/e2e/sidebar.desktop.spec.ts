import { expect, openShell, test } from './fixtures';

// FT-541: on a big screen the side menu is docked at the left, 256 px open or
// a 56 px icon rail; the menu button switches, and the choice is kept on this
// device.

test('the menu button makes it a rail, and the choice is kept on reload', async ({ page }) => {
  await openShell(page);
  const nav = page.getByRole('navigation', { name: 'Main', exact: true });
  const wide = (await nav.boundingBox())?.width ?? 0;
  expect(Math.round(wide)).toBe(256);
  await nav.getByRole('button', { name: 'Make the side menu narrow' }).click();
  await expect.poll(async () => Math.round((await nav.boundingBox())?.width ?? 0)).toBe(56);
  // the names are still there for a screen reader, and the links still work
  await nav.getByRole('link', { name: 'Notes', exact: true }).click();
  await expect(page).toHaveURL(/\/notes$/);
  // the page sits beside the rail, not under it
  const main = await page.getByRole('main').boundingBox();
  expect(Math.round(main?.x ?? 0)).toBe(56);
  await page.reload();
  await expect.poll(async () => Math.round((await nav.boundingBox())?.width ?? 0)).toBe(56);
  await nav.getByRole('button', { name: 'Open the side menu wide' }).click();
  await expect.poll(async () => Math.round((await nav.boundingBox())?.width ?? 0)).toBe(256);
});
