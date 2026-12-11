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
  await nav.getByRole('link', { name: 'Assets', exact: true }).click();
  await expect(page).toHaveURL(/\/assets$/);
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

test('the drawer is as wide as its longest entry, within the screen', async ({ page }) => {
  await openShell(page);
  const nav = await openMenu(page);
  const f = await nav.evaluate((el) => {
    // Notifications with its bubble counts as an entry too
    const links = [...el.querySelectorAll<HTMLElement>('a[data-menu], button.bell')];
    const dlg = el.closest('dialog')!;
    const s = getComputedStyle(el);
    const natural = (e: HTMLElement) => {
      const was = e.style.width;
      e.style.width = 'max-content';
      const w = e.getBoundingClientRect().width;
      e.style.width = was;
      return w;
    };
    return {
      width: dlg.getBoundingClientRect().width,
      widest: Math.max(...links.map(natural)),
      pad: parseFloat(s.paddingLeft) + parseFloat(s.paddingRight),
      clipped: links.filter((a) => a.scrollWidth > a.clientWidth + 0.5).length,
    };
  });
  expect(f.clipped).toBe(0);
  // its own border is the 1 px extra
  expect(f.width).toBeLessThanOrEqual(f.widest + f.pad + 2);
  expect(f.width).toBeLessThanOrEqual((page.viewportSize()?.width ?? 0) * 0.85 + 1);
});
