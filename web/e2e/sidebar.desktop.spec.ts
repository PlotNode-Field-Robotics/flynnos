import type { Locator, Page } from '@playwright/test';
import { expect, openShell, test } from './fixtures';
import { mockApi, newState } from './mockapi';

// FT-541: on a big screen the side menu is docked at the left, open (as wide
// as its longest entry, FT-541 audit) or a 56 px icon rail; the menu button
// switches, and the choice is kept on this device.

/** The open menu's width, and the natural width of its widest entry (label, icon and padding, as if nothing stretched it). */
async function fit(nav: Locator) {
  return nav.evaluate((el) => {
    const entries = [...el.querySelectorAll<HTMLElement>('a[data-menu], button.bell')];
    const natural = (e: HTMLElement) => {
      const was = e.style.width;
      e.style.width = 'max-content';
      const w = e.getBoundingClientRect().width;
      e.style.width = was;
      return w;
    };
    const widths = entries.map((e) => ({ name: e.textContent?.trim() ?? '', w: natural(e) }));
    const widest = Math.max(...widths.map((x) => x.w));
    const clipped = entries.filter((e) => e.scrollWidth > e.clientWidth + 0.5).map((e) => e.textContent?.trim());
    const s = getComputedStyle(el);
    const pad = parseFloat(s.paddingLeft) + parseFloat(s.paddingRight) + parseFloat(s.borderLeftWidth) + parseFloat(s.borderRightWidth);
    return { width: el.getBoundingClientRect().width, widest, widestName: widths.find((x) => x.w === widest)?.name ?? '', pad, clipped };
  });
}

/** Signed in with nothing waiting: no Notifications bubble, so the labels alone set the width. */
async function openQuiet(page: Page) {
  const state = newState({ signedIn: true });
  (state.home.health as Record<string, unknown>).devices = { worst: null, checked: 0, off: 0, targets: [] };
  state.home.digest = { ...state.home.digest, needs_flynn: { total: 0, rows: [] } };
  await mockApi(page, state);
  await page.goto('/');
  await expect(page.getByRole('main')).toBeVisible();
}

/** The page's left edge beside the docked menu. */
async function mainX(page: Page) {
  return Math.round((await page.getByRole('main').boundingBox())?.x ?? -1);
}

test('open, the menu is as wide as its longest entry plus a little, and the page sits beside it', async ({ page }) => {
  await openQuiet(page);
  const nav = page.getByRole('navigation', { name: 'Main', exact: true });
  const f = await fit(nav);
  // nothing is cut off, and there is no spare room beyond the widest entry
  expect(f.clipped).toEqual([]);
  expect(f.width).toBeGreaterThanOrEqual(f.widest + f.pad - 1);
  expect(f.width).toBeLessThanOrEqual(f.widest + f.pad + 2);
  // within the floor (10rem) and the ceiling (20rem)
  expect(f.width).toBeGreaterThanOrEqual(160);
  expect(f.width).toBeLessThanOrEqual(320);
  // today the longest is "Recent changes": it sets the width
  expect(f.widestName).toBe('Recent changes');
  await expect.poll(() => mainX(page)).toBe(Math.ceil(f.width));
});

test('the width is measured, not fixed: hiding the longest entry narrows the menu', async ({ page }) => {
  await page.addInitScript(() => {
    // only on the first load: the reload below must see the entry again
    if (!sessionStorage.getItem('menu-set')) {
      sessionStorage.setItem('menu-set', '1');
      localStorage.setItem('flynnos.menu', JSON.stringify({ v: 1, order: [], hidden: ['changes'] }));
    }
  });
  await openQuiet(page);
  const nav = page.getByRole('navigation', { name: 'Main', exact: true });
  await expect(nav.getByRole('link', { name: 'Recent changes', exact: true })).toHaveCount(0);
  const narrow = await fit(nav);
  expect(narrow.clipped).toEqual([]);
  await page.evaluate(() => localStorage.removeItem('flynnos.menu'));
  await page.reload();
  await expect(nav.getByRole('link', { name: 'Recent changes', exact: true })).toBeVisible();
  const wide = await fit(nav);
  expect(wide.width).toBeGreaterThan(narrow.width);
  await expect.poll(() => mainX(page)).toBe(Math.ceil(wide.width));
});

test('the menu button makes it a rail, and the choice is kept on reload', async ({ page }) => {
  await openShell(page);
  const nav = page.getByRole('navigation', { name: 'Main', exact: true });
  const wide = Math.round((await nav.boundingBox())?.width ?? 0);
  expect(wide).toBeGreaterThan(56);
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
  await expect.poll(async () => Math.round((await nav.boundingBox())?.width ?? 0)).toBe(wide);
  await expect.poll(() => mainX(page)).toBeGreaterThanOrEqual(wide);
});

test('Profile: hidden puts the menu behind the menu button; auto follows the width', async ({ page }) => {
  await openShell(page, '/profile');
  const docked = page.getByRole('navigation', { name: 'Main', exact: true });
  await expect(docked).toBeVisible();
  await page.locator('[data-sidebar-layout="hidden"]').click();
  await expect(page.locator('[data-sidebar-layout="hidden"]')).toHaveAttribute('aria-pressed', 'true');
  await expect(docked).toBeHidden();
  expect(Math.round((await page.getByRole('main').boundingBox())?.x ?? -1)).toBe(0);
  // the drawer works at desktop width too, and the choice is kept on reload
  await page.reload();
  await page.getByRole('button', { name: 'Open menu' }).click();
  const drawer = page.getByRole('dialog', { name: 'Menu' });
  await expect(drawer.getByRole('link', { name: 'Tickets', exact: true })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(drawer).toBeHidden();
  // auto: open wide at 1440, a rail at 1000
  await page.locator('[data-sidebar-layout="auto"]').click();
  await expect.poll(async () => Math.round((await docked.boundingBox())?.width ?? 0)).toBeGreaterThan(56);
  const open = Math.round((await docked.boundingBox())?.width ?? 0);
  await page.setViewportSize({ width: 1000, height: 900 });
  await expect.poll(async () => Math.round((await docked.boundingBox())?.width ?? 0)).toBe(56);
  await page.locator('[data-sidebar-layout="docked"]').click();
  await expect.poll(async () => Math.round((await docked.boundingBox())?.width ?? 0)).toBe(open);
});

test('with something waiting, the bubble beside Notifications fits too', async ({ page }) => {
  await openShell(page);
  const nav = page.getByRole('navigation', { name: 'Main', exact: true });
  await expect(nav.getByTestId('bell-count')).toBeVisible();
  const f = await fit(nav);
  expect(f.clipped).toEqual([]);
  expect(f.width).toBeLessThanOrEqual(f.widest + f.pad + 2);
});
