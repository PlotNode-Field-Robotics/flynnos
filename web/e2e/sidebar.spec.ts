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
  // the first list is the main five (Home carries the light's count beside its name)
  const main = lists.first().getByRole('link');
  await expect(main).toHaveCount(MAIN.length);
  for (const [i, name] of MAIN.entries()) await expect(main.nth(i)).toContainText(name);
  const more = nav.getByRole('list', { name: 'More' });
  for (const name of ['Search', 'Capture', 'Assets', 'Views', 'GitHub', 'Recent changes', 'More']) {
    await expect(more.getByRole('link', { name, exact: true })).toBeVisible();
  }
  // every entry is a 44 px target
  for (const link of await nav.getByRole('link').all()) {
    expect((await link.boundingBox())?.height ?? 0).toBeGreaterThanOrEqual(44);
  }
});

test('Tickets, Codex and GEM open the existing screens; Notes says it is coming', async ({ page }) => {
  await openShell(page);
  for (const [name, url, heading] of [
    ['Tickets', /\/views\?kind=task/, 'Views'],
    ['Codex', /\/views\?kind=article/, 'Views'],
    ['GEM', /\/help$/, 'Help'],
    ['Notes', /\/notes$/, 'Notes'],
  ] as const) {
    await (await openMenu(page)).getByRole('link', { name, exact: true }).click();
    await expect(page).toHaveURL(url);
    await expect(page.getByRole('main').getByRole('heading', { name: heading, exact: true })).toBeVisible();
    await expect((await openMenu(page)).getByRole('link', { name, exact: true })).toHaveAttribute('aria-current', 'page');
    if (phone(page.viewportSize()?.width ?? 0)) await page.keyboard.press('Escape');
  }
  // Notes shows no made-up notes, only what it is waiting for
  await expect(page.getByRole('main')).toContainText('Coming in stage 4');
});

test('the top bar is 56 px, names the screen, and holds Commands', async ({ page }) => {
  await openShell(page, '/search');
  const bar = page.locator('header.topbar');
  const box = await bar.boundingBox();
  expect(Math.round(box?.height ?? 0)).toBeGreaterThanOrEqual(56);
  expect(Math.round(box?.height ?? 0)).toBeLessThanOrEqual(58);
  await expect(page.getByTestId('top-title')).toHaveText('Search');
  await expect(bar.getByRole('button', { name: 'Commands' })).toBeVisible();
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
  // from plain Views, so Back past Tickets must light Views again
  await openShell(page, '/views');
  const lit = async (name: string) => {
    await expect((await openMenu(page)).getByRole('link', { name, exact: true })).toHaveAttribute('aria-current', 'page');
    if (phone(page.viewportSize()?.width ?? 0)) await page.keyboard.press('Escape');
    await expect(page.getByTestId('top-title')).toHaveText(name);
  };
  await lit('Views');
  await (await openMenu(page)).getByRole('link', { name: 'Tickets', exact: true }).click();
  await expect(page).toHaveURL(/\/views\?kind=task/);
  await lit('Tickets');
  await (await openMenu(page)).getByRole('link', { name: 'Codex', exact: true }).click();
  await expect(page).toHaveURL(/\/views\?kind=article/);
  await lit('Codex');

  await page.goBack();
  await expect(page).toHaveURL(/\/views\?kind=task/);
  await lit('Tickets');
  // (Views writes its kind into the address in place; the entry follows how the step began)
  await page.goBack();
  await lit('Views');
  await page.goForward();
  await expect(page).toHaveURL(/\/views\?kind=task/);
  await lit('Tickets');
  await page.goForward();
  await expect(page).toHaveURL(/\/views\?kind=article/);
  await lit('Codex');
});
