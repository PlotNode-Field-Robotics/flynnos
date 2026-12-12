import type { Page } from '@playwright/test';
import { expect, openMenu, openShell, test } from './fixtures';

// FT-541 audit 2: Back sits at the left of the top bar only where it is
// needed: on a sub-page (an item, Profile, Notifications), never on a top
// place like Tickets or Codex. It returns to the list the item was opened
// from, or (opened straight from a link) goes up a level, like Home
// Assistant's arrow. There is no Forward button. Runs at 1440 and 390 px.

const back = (page: Page) => page.locator('header.topbar').getByRole('button', { name: 'Back', exact: true });
const forward = (page: Page) => page.locator('header.topbar').getByRole('button', { name: 'Forward', exact: true });

async function pick(page: Page, name: string) {
  await (await openMenu(page)).getByRole('link', { name, exact: true }).click();
}

test('top places have no Back and there is never a Forward, even with steps behind', async ({ page }) => {
  await openShell(page, '/');
  await expect(back(page)).toHaveCount(0);
  await pick(page, 'Tickets');
  await expect(page).toHaveURL(/\/views\?kind=task/);
  await pick(page, 'Codex');
  await expect(page).toHaveURL(/\/views\?kind=article/);
  // Codex is a top place: no arrow that would lead back to Tickets
  await expect(back(page)).toHaveCount(0);
  await expect(forward(page)).toHaveCount(0);
  await page.goBack();
  await expect(page).toHaveURL(/\/views\?kind=task/);
  await expect(back(page)).toHaveCount(0);
  await expect(forward(page)).toHaveCount(0);
});

test('an item opened from its list: Back returns to that list', async ({ page }) => {
  await openShell(page, '/');
  await pick(page, 'Tickets');
  await expect(page).toHaveURL(/\/views\?kind=task/);
  await page.getByRole('main').locator('a[href^="/i/"]').first().click();
  await expect(page).toHaveURL(/\/i\//);
  await expect(back(page)).toBeVisible();
  // at the left of the bar, before the title, a 44 px target
  const b = await back(page).boundingBox();
  const t = await page.getByTestId('top-title').boundingBox();
  expect((b?.x ?? 0) + (b?.width ?? 0)).toBeLessThanOrEqual((t?.x ?? 0) + 1);
  expect(Math.round(b?.width ?? 0)).toBeGreaterThanOrEqual(44);
  await back(page).click();
  await expect(page).toHaveURL(/\/views\?kind=task/);
  await expect(page.getByTestId('top-title')).toHaveText('Tickets');
});

test('on a sub-page opened from a link, Back goes up to its list or screen', async ({ page }) => {
  for (const [path, up, title] of [
    ['/i/FT-1', /\/views\?kind=task$/, 'Tickets'],
    ['/i/CDX-1', /\/views\?kind=article$/, 'Codex'],
    ['/categories', /\/views\?kind=task$/, 'Tickets'],
    ['/profile', /\/settings$/, 'Settings'],
    ['/notifications', /\/$/, 'Home'],
  ] as const) {
    await openShell(page, path);
    await expect(back(page)).toBeVisible();
    const steps = await page.evaluate(() => history.length);
    await back(page).click();
    await expect(page).toHaveURL(up);
    await expect(page.getByTestId('top-title')).toHaveText(title);
    // up a level replaces the entry: no loop back to the sub-page
    expect(await page.evaluate(() => history.length)).toBe(steps);
    await expect(back(page)).toHaveCount(0);
  }
});
