import { readdirSync, readFileSync } from 'node:fs';
import type { Page } from '@playwright/test';
import { expect, openShell, test } from './fixtures';

// Plain links, "show me" on every screen, and the way out of a note or a
// decision opened as an item (FT-1633, FT-1634, FT-1637). All data is synthetic.

const back = (page: Page) => page.locator('header.topbar').getByRole('button', { name: 'Back', exact: true });

/** A mark on the document: a full load loses it. */
const markDocument = (page: Page) => page.evaluate(() => ((window as unknown as { __same?: boolean }).__same = true));
const sameDocument = (page: Page) => page.evaluate(() => (window as unknown as { __same?: boolean }).__same === true);

for (const [screen, link] of [
  ['work', /FT-33 Synthetic next thing/],
  ['loops', /OL-3/],
] as const) {
  test(`a row on ${screen} opens in place, and Back returns to /${screen}`, async ({ page }) => {
    await openShell(page, `/${screen}`);
    const row = page.getByRole('main').getByRole('link', { name: link });
    await expect(row).toBeVisible();
    await markDocument(page);
    await row.click();
    await expect(page).toHaveURL(/\/i\/[A-Z]+-\d+$/);
    expect(await sameDocument(page)).toBe(true);
    await back(page).click();
    await expect(page).toHaveURL(new RegExp(`/${screen}$`));
    expect(await sameDocument(page)).toBe(true);
  });
}

// every screen file: a show moves the tab, offers "Open", or the screen is on this list
const NEVER = ['signin', 'enrol', 'security', 'approve', 'ext-authorize'];
const SCREENS = readdirSync(new URL('../src/screens/', import.meta.url)).map(
  (f) => JSON.parse(readFileSync(new URL(`../src/screens/${f}`, import.meta.url), 'utf8')) as { id: string; path: string },
);

// signin sends a signed-in person on; approve and item carry an id (item is covered in follow.spec.ts)
for (const s of SCREENS.filter((d) => !d.path.includes('<') && d.id !== 'signin')) {
  test(`a show on the ${s.id} screen ${NEVER.includes(s.id) ? 'is dropped' : 'moves or offers'}`, async ({ page }) => {
    const state = await openShell(page, s.path, { eventsRetryMs: 100 });
    const path = new URL(page.url()).pathname;
    state.events.push(`event: show\ndata: ${JSON.stringify({ path: '/i/FT-1', label: 'Pump A history', seq: 1 })}\n\n`);
    const offer = page.getByRole('button', { name: 'Claude offers a page' });
    if (NEVER.includes(s.id)) {
      await expect.poll(() => state.events.length).toBe(0);
      // the stream is asked again only after the frame was handled
      await page.waitForRequest((r) => new URL(r.url()).pathname === '/events');
      expect(new URL(page.url()).pathname).toBe(path);
      await expect(offer).toHaveCount(0);
    } else {
      await expect.poll(async () => new URL(page.url()).pathname === '/i/FT-1' || (await offer.isVisible())).toBe(true);
    }
  });
}

for (const [id, kind, screen, name] of [
  ['NT-1', 'note', 'notes', 'Notes'],
  ['F-1', 'decision', 'decisions', 'Decisions'],
] as const) {
  test(`${id} opened as an item leads to ${name}, and Back from a direct link goes there`, async ({ page }) => {
    const state = await openShell(page, '/');
    state.detail[id] = { ...(state.detail['FT-1'] as object), id, kind };
    await page.goto(`/i/${id}`);
    await page.getByRole('link', { name: `Open in ${name}` }).click();
    await expect(page).toHaveURL(new RegExp(`/${screen}\\?id=${id}$`));
    await page.goto(`/i/${id}`);
    await back(page).click();
    await expect(page).toHaveURL(new RegExp(`/${screen}$`));
  });
}
