import { DRAWER_BELOW, expect, openMenu, openShell, test } from './fixtures';

// The Home Assistant-style shell (FT-541): a side menu docked at the left on a
// big screen (open wide or an icon rail), a drawer below 870 px that closes
// when you pick a place, and a 56 px top bar on every screen. The light grid
// sits behind every screen.

const phone = (width: number) => width < DRAWER_BELOW;
const MAIN = ['Home', 'Tickets', 'Codex', 'GEM', 'Notes'];

test('the menu lists the five main places in order, then the More group', async ({ page }) => {
  await openShell(page);
  const nav = await openMenu(page);
  const lists = nav.getByRole('list');
  // the first list is the main five
  const main = lists.first().getByRole('link');
  await expect(main).toHaveCount(MAIN.length);
  for (const [i, name] of MAIN.entries()) await expect(main.nth(i)).toContainText(name);
  const more = nav.getByRole('list', { name: 'More' });
  for (const name of ['Work', 'Review', 'Assets', 'GitHub', 'Recent changes', 'All screens']) {
    await expect(more.getByRole('link', { name, exact: true })).toBeVisible();
  }
  // no generic Views entry (Tickets and Codex open it preset) and no "More" page entry (FT-541 audit)
  await expect(nav.getByRole('link', { name: 'Views', exact: true })).toHaveCount(0);
  await expect(nav.getByRole('link', { name: 'More', exact: true })).toHaveCount(0);
  // Search and Capture moved to the top bar (FT-541 audit)
  await expect(nav.getByRole('link', { name: 'Search', exact: true })).toHaveCount(0);
  await expect(nav.getByRole('link', { name: 'Capture', exact: true })).toHaveCount(0);
  // every entry is a 44 px target
  for (const link of await nav.getByRole('link').all()) {
    expect((await link.boundingBox())?.height ?? 0).toBeGreaterThanOrEqual(44);
  }
});

// FT-1641
test('Work and Review are in the menu, open their screens and light up there', async ({ page }) => {
  await openShell(page);
  for (const [name, url] of [
    ['Work', /\/work$/],
    ['Review', /\/review$/],
  ] as const) {
    await (await openMenu(page)).getByRole('link', { name, exact: true }).click();
    await expect(page).toHaveURL(url);
    await expect((await openMenu(page)).getByRole('link', { name, exact: true })).toHaveAttribute('aria-current', 'page');
    if (phone(page.viewportSize()?.width ?? 0)) await page.keyboard.press('Escape');
  }
});

// FT-1641: a menu order saved before these entries existed still gets them
test('a saved menu order keeps its order and hidden entries, and gains Work and Review', async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem(
      'flynnos.menu',
      JSON.stringify({ v: 1, order: ['changes', 'assets', 'devices', 'guides', 'github', 'more'], hidden: ['assets'] }),
    );
  });
  await openShell(page);
  const more = (await openMenu(page)).getByRole('list', { name: 'More' });
  await expect(more.getByRole('link')).toHaveText(['Recent changes', 'Devices', 'Guides', 'GitHub', 'All screens', 'Work', 'Now', 'Review', 'Kora']);
});

test('Tickets, Codex, GEM and Notes open their screens', async ({ page }) => {
  await openShell(page);
  for (const [name, url, heading] of [
    ['Tickets', /\/views\?kind=task/, 'Tickets'],
    ['Codex', /\/codex$/, 'Codex'],
    ['GEM', /\/help$/, 'GEM'],
    ['Notes', /\/notes$/, 'Notes'],
  ] as const) {
    await (await openMenu(page)).getByRole('link', { name, exact: true }).click();
    await expect(page).toHaveURL(url);
    await expect(page.getByRole('main').getByRole('heading', { name: heading, exact: true })).toBeVisible();
    await expect((await openMenu(page)).getByRole('link', { name, exact: true })).toHaveAttribute('aria-current', 'page');
    if (phone(page.viewportSize()?.width ?? 0)) await page.keyboard.press('Escape');
  }
  // Notes shows no made-up notes: with none, it says why (RL-16)
  await expect(page.getByRole('main')).toContainText('There are no notes yet.');
});

// FT-541 audit: the Commands button used to sit at the top right; it is
// hidden now (the palette stays, as Cmd K: touch.desktop.spec.ts), and
// Search sits there as a magnifying glass
test('the top bar is 56 px, names the screen, holds Search, and shows no Commands button', async ({ page }) => {
  await openShell(page, '/');
  const bar = page.locator('header.topbar');
  const box = await bar.boundingBox();
  expect(Math.round(box?.height ?? 0)).toBeGreaterThanOrEqual(56);
  expect(Math.round(box?.height ?? 0)).toBeLessThanOrEqual(58);
  await expect(bar.getByRole('button', { name: 'Commands' })).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Commands' })).toHaveCount(0);
  const search = bar.getByRole('button', { name: 'Search', exact: true });
  await expect(search).toBeVisible();
  // an icon only: no words on it, a 44 px target, at the right end of the bar
  await expect(search).toHaveText('');
  const s = await search.boundingBox();
  expect(Math.round(s?.width ?? 0)).toBeGreaterThanOrEqual(44);
  expect((s?.x ?? 0) + (s?.width ?? 0)).toBeGreaterThan((box?.width ?? 0) - 80);
  await search.click();
  await expect(page).toHaveURL(/\/search$/);
  await expect(page.getByTestId('top-title')).toHaveText('Search');
  await expect(page.getByRole('main')).toContainText('items in the index on this device');
});

test('Settings wears a cog wheel, not the sun', async ({ page }) => {
  await openShell(page);
  const nav = await openMenu(page);
  const d = await nav.locator('[data-menu="settings"] svg path').getAttribute('d');
  // a cog: one closed ring of teeth (many corners) and the hub; the old sun was eight loose rays
  expect(d).toBeTruthy();
  const subpaths = (d ?? '').match(/M/g)?.length ?? 0;
  expect(subpaths).toBe(2);
  expect((d ?? '').match(/L/g)?.length ?? 0).toBeGreaterThanOrEqual(24);
  expect(d).toContain('z');
});

// the grid is drawn once, by the shell, behind the content area of every screen,
// in each theme (the project runs these at 1440 and 390 px)
for (const [name, path] of [
  ['Home', '/'],
  ['Tickets', '/views?kind=task'],
  ['Settings', '/settings'],
] as const) {
  for (const theme of ['field-kit', 'amber-bbs', 'neon-tiling']) {
    test(`the light grid sits behind ${name} (${theme})`, async ({ page }) => {
      await page.addInitScript((t) => localStorage.setItem('flynnos.appearance', JSON.stringify({ theme: t })), theme);
      await openShell(page, path);
      const main = page.locator('main#main');
      await expect(main).toBeVisible();
      const css = await main.evaluate((el) => {
        const probe = document.createElement('i');
        probe.style.color = 'var(--grid-line)';
        el.appendChild(probe);
        const line = getComputedStyle(probe).color;
        probe.remove();
        const s = getComputedStyle(el);
        return { image: s.backgroundImage, size: s.backgroundSize, line };
      });
      expect(css.size).toBe('40px 40px');
      expect(css.image.match(/linear-gradient/g)?.length).toBe(2);
      expect(css.image).toContain('90deg');
      // the lines are the theme's own --grid-line, not a copy
      expect(css.image).toContain(css.line);
      // drawn once: Home's old wrapper is gone
      await expect(page.locator('.home-grid')).toHaveCount(0);
    });
  }
}

test('Back and Forward between Tickets and Codex move the lit entry and the title', async ({ page }) => {
  // from Assets, so Back past Tickets must light Assets again (there is no generic Views entry)
  await openShell(page, '/assets');
  const lit = async (name: string) => {
    await expect((await openMenu(page)).getByRole('link', { name, exact: true })).toHaveAttribute('aria-current', 'page');
    if (phone(page.viewportSize()?.width ?? 0)) await page.keyboard.press('Escape');
    await expect(page.getByTestId('top-title')).toHaveText(name);
  };
  await lit('Assets');
  await (await openMenu(page)).getByRole('link', { name: 'Tickets', exact: true }).click();
  await expect(page).toHaveURL(/\/views\?kind=task/);
  await lit('Tickets');
  await (await openMenu(page)).getByRole('link', { name: 'Codex', exact: true }).click();
  await expect(page).toHaveURL(/\/codex$/);
  await lit('Codex');

  await page.goBack();
  await expect(page).toHaveURL(/\/views\?kind=task/);
  await lit('Tickets');
  await page.goBack();
  await expect(page).toHaveURL(/\/assets$/);
  await lit('Assets');
  await page.goForward();
  await expect(page).toHaveURL(/\/views\?kind=task/);
  await lit('Tickets');
  await page.goForward();
  await expect(page).toHaveURL(/\/codex$/);
  await lit('Codex');
});
