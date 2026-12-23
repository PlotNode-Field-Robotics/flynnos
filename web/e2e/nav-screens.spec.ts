import type { Page } from '@playwright/test';
import { expect, openShell, test } from './fixtures';

// Moving between screens: scroll position (FT-1671), the "Update ready" row
// (FT-1672), Search's Enter, click and cursor (FT-1673) and links to a device
// (FT-1675). All data is synthetic.

const scrolled = (page: Page) => page.evaluate(() => Math.round(scrollY));

test('a new screen starts at the top, and Back keeps the old position', async ({ page }) => {
  await page.setViewportSize({ width: page.viewportSize()!.width, height: 320 });
  await openShell(page, '/more');
  // All screens' rows are buttons; Recent changes moves no focus, so only the router moves the page
  const row = page.getByRole('main').locator('button[data-screen="changes"]');
  await expect(row).toBeVisible();
  // keep every screen tall (main stays mounted), so a kept position would show
  await page.evaluate(() => (document.getElementById('main')!.style.minHeight = '3000px'));
  await page.evaluate(() => scrollTo(0, 600));
  await expect.poll(() => scrolled(page)).toBe(600);
  // dispatched: a real click would first scroll the row into view
  await row.dispatchEvent('click');
  await expect(page).toHaveURL(/\/changes$/);
  await expect.poll(() => scrolled(page)).toBe(0);
  await page.goBack();
  await expect(page).toHaveURL(/\/more$/);
  await expect.poll(() => scrolled(page)).toBe(600);
});

test('"Update ready" takes its own row and can be put aside', async ({ page }) => {
  await page.route('**/api/v1/build', (r) =>
    r.fulfill({ json: { api: 1, server: 'test-stand-in', web: 'synthetic-newer', client_stale: true } }),
  );
  await openShell(page, '/capture');
  const row = page.getByRole('status').filter({ hasText: 'Update ready' });
  await expect(row.getByRole('button', { name: 'Reload' })).toBeVisible();
  const notice = (await row.boundingBox())!;
  const main = (await page.getByRole('main').boundingBox())!;
  expect(notice.y + notice.height).toBeLessThanOrEqual(main.y + 1);
  await row.getByRole('button', { name: 'Later' }).click();
  await expect(row).toHaveCount(0);
});

test('Search has the cursor, and Enter opens the best match', async ({ page }) => {
  await openShell(page, '/search');
  const box = page.getByRole('main').getByRole('searchbox', { name: 'Search' });
  await expect(box).toBeFocused();
  await box.fill('generator');
  const best = await page.getByRole('main').locator('[data-find-card]').getAttribute('data-find-card');
  await box.press('Enter');
  await expect(page).toHaveURL(new RegExp(`/i/${best}$`));
});

test('a click on a search row opens that item', async ({ page }) => {
  await openShell(page, '/search');
  await page.getByRole('main').getByRole('searchbox', { name: 'Search' }).fill('generator');
  const row = page.getByRole('main').locator('[data-find-item]').first();
  const id = await row.getAttribute('data-find-item');
  await row.click();
  await expect(page).toHaveURL(new RegExp(`/i/${id}$`));
});

test("an article's link to a device opens it on Devices", async ({ page }) => {
  const state = await openShell(page, '/');
  const t = Date.UTC(2026, 11, 1);
  state.detail['CDX-1'] = {
    id: 'CDX-1',
    kind: 'article',
    v: 'v:1',
    title: 'Synthetic bench notes',
    created: t,
    updated: t,
    closed: null,
    provenance: { by: 'flynn', prov: 'flynn' },
    fields: [],
    parent: null,
    children: [],
    links: [{ link: 'LK-90', ty: 'relates', dir: 'out', says: 'relates to', id: 'DV-1', kind: 'device', title: 'bench-rig' }],
    history: [],
    article: {
      type: 'note',
      area: null,
      why: null,
      body: 'Synthetic text.',
      notes: null,
      tags: [],
      need: [],
      applies: {},
      claims: [],
      pinned: false,
      favorite: false,
      label: null,
      files: [],
      current: 1,
      versions: [{ v: 1, t, by: 'flynn', prov: 'flynn', what: 'created', fields: [] }],
    },
  };
  await page.goto('/i/CDX-1');
  await page.getByRole('main').locator('table').getByRole('link', { name: 'DV-1' }).click();
  await expect(page).toHaveURL(/\/devices\?d=DV-1$/);
  await expect(page.getByTestId('pane')).toBeVisible();
});
