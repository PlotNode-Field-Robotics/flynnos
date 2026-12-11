import type { Page } from '@playwright/test';
import { DRAWER_BELOW, expect, openMenu, openShell, test } from './fixtures';

// FT-541 audit: Back and Forward at the left of the top bar, Home
// Assistant-style. Back shows when there is a step of ours to go back to, or
// on a sub-page (it goes up a level when the page was opened straight from a
// link); Forward shows only when a step lies ahead. Both use the browser's
// history, so the lit menu entry follows them. Runs at 1440 and 390 px.

const phone = (page: Page) => (page.viewportSize()?.width ?? 0) < DRAWER_BELOW;
const back = (page: Page) => page.locator('header.topbar').getByRole('button', { name: 'Back', exact: true });
const forward = (page: Page) => page.locator('header.topbar').getByRole('button', { name: 'Forward', exact: true });

/** The lit menu entry, by its key (Home's name can carry a count). */
async function lit(page: Page, key: string) {
  await expect((await openMenu(page)).locator('a[aria-current="page"]')).toHaveAttribute('data-menu', key);
  if (phone(page)) await page.keyboard.press('Escape');
}

async function pick(page: Page, name: string) {
  await (await openMenu(page)).getByRole('link', { name, exact: true }).click();
}

test('Back and Forward show only when there is somewhere to go, and keep the lit entry', async ({ page }) => {
  await openShell(page, '/');
  await expect(back(page)).toHaveCount(0);
  await expect(forward(page)).toHaveCount(0);

  await pick(page, 'Tickets');
  await expect(page).toHaveURL(/\/views\?kind=task/);
  await expect(back(page)).toBeVisible();
  await expect(forward(page)).toHaveCount(0);
  // at the left of the bar, before the title
  const b = await back(page).boundingBox();
  const t = await page.getByTestId('top-title').boundingBox();
  expect((b?.x ?? 0) + (b?.width ?? 0)).toBeLessThanOrEqual((t?.x ?? 0) + 1);
  expect(Math.round(b?.width ?? 0)).toBeGreaterThanOrEqual(44);

  await pick(page, 'Codex');
  await expect(page).toHaveURL(/\/views\?kind=article/);
  await back(page).click();
  await expect(page).toHaveURL(/\/views\?kind=task/);
  await expect(page.getByTestId('top-title')).toHaveText('Tickets');
  await lit(page, 'tickets');
  await expect(forward(page)).toBeVisible();

  await back(page).click();
  await expect(page).toHaveURL(/\/$/);
  await expect(back(page)).toHaveCount(0);
  await expect(forward(page)).toBeVisible();
  await lit(page, 'home');

  await forward(page).click();
  await expect(page).toHaveURL(/\/views\?kind=task/);
  await lit(page, 'tickets');
  await forward(page).click();
  await expect(page).toHaveURL(/\/views\?kind=article/);
  await expect(page.getByTestId('top-title')).toHaveText('Codex');
  await expect(forward(page)).toHaveCount(0);

  // a new step drops what lay ahead
  await back(page).click();
  await expect(forward(page)).toBeVisible();
  await pick(page, 'Notes');
  await expect(page).toHaveURL(/\/notes$/);
  await expect(forward(page)).toHaveCount(0);
});

test('Forward survives a reload; the browser\'s own Back and Forward agree with the buttons', async ({ page }) => {
  await openShell(page, '/');
  await pick(page, 'Assets');
  await expect(page).toHaveURL(/\/assets$/);
  await page.goBack();
  await expect(page).toHaveURL(/\/$/);
  await expect(forward(page)).toBeVisible();
  await page.reload();
  await expect(page.getByRole('main')).toBeVisible();
  await expect(forward(page)).toBeVisible();
  await expect(back(page)).toHaveCount(0);
  await page.goForward();
  await expect(page).toHaveURL(/\/assets$/);
  await expect(forward(page)).toHaveCount(0);
  await expect(back(page)).toBeVisible();
});

test('on a sub-page opened from a link, Back goes up a level, like Home Assistant\'s arrow', async ({ page }) => {
  for (const [path, up, title] of [
    ['/security', /\/more$/, 'All screens'],
    // (Views writes its default kind into the address in place once drawn; with
    // no generic Views entry, that lights Tickets)
    ['/i/FT-1', /\/views(\?kind=task)?$/, 'Tickets'],
    ['/profile', /\/settings$/, 'Settings'],
  ] as const) {
    await openShell(page, path);
    await expect(back(page)).toBeVisible();
    await expect(forward(page)).toHaveCount(0);
    const steps = await page.evaluate(() => history.length);
    await back(page).click();
    await expect(page).toHaveURL(up);
    await expect(page.getByTestId('top-title')).toHaveText(title);
    // up a level replaces the entry: no loop back to the sub-page
    expect(await page.evaluate(() => history.length)).toBe(steps);
    // a top place opened this way has nothing to go back to
    await expect(back(page)).toHaveCount(0);
  }
});

test('a top place opened from a link has no Back; a step to a sub-page goes back, not up', async ({ page }) => {
  await openShell(page, '/views?kind=task');
  await expect(back(page)).toHaveCount(0);
  await openShell(page, '/more');
  await expect(back(page)).toHaveCount(0);
  await page.getByRole('button', { name: /Security/ }).click();
  await expect(page).toHaveURL(/\/security$/);
  await back(page).click();
  await expect(page).toHaveURL(/\/more$/);
  await expect(forward(page)).toBeVisible();
});
