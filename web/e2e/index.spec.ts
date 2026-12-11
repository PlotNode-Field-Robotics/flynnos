import { readFileSync, readdirSync } from 'node:fs';
import { expect, openMenu, openShell, test } from './fixtures';

// All screens (FT-53, folded by the FT-541 audit): one page at /more lists
// every screen, built from the screen files, then This build and Install.
// A screen reached only preset (Views) is listed by its presets (Tickets,
// Codex), never as the generic screen. The old /index sends here. The start
// page (kept in this browser only, like Appearance) is chosen on Settings.

interface Def {
  id: string;
  order: number;
  label?: string;
  menu?: { label?: string; query?: string } | { label?: string; query?: string }[];
}
// the rows come from the screen files themselves (web/src/screens), so a new screen needs no edit here
const NAMES = readdirSync(new URL('../src/screens/', import.meta.url))
  .filter((f) => f.endsWith('.json'))
  .map((f) => JSON.parse(readFileSync(new URL(`../src/screens/${f}`, import.meta.url), 'utf8')) as Def)
  .filter((d) => d.label !== undefined && d.id !== 'more')
  .sort((a, b) => a.order - b.order)
  .flatMap((d) => {
    const menu = d.menu === undefined ? [] : Array.isArray(d.menu) ? d.menu : [d.menu];
    if (menu.length > 0 && menu.every((m) => m.query)) return menu.map((m) => m.label ?? (d.label as string));
    return [d.label as string];
  });
const KEY = 'flynnos.start';

test('every screen is one row, built from the screen files, and a row opens its screen', async ({ page }) => {
  await openShell(page, '/more');
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('All screens');
  const rows = page.getByRole('list', { name: 'Screens' }).getByRole('button');
  await expect(rows).toHaveCount(NAMES.length);
  for (const [i, name] of NAMES.entries()) await expect(rows.nth(i)).toHaveAccessibleName(name);
  // the generic Views screen is not a row (Tickets and Codex are), nor this page, an item or sign-in
  expect(NAMES).not.toContain('Views');
  await expect(page.locator('[data-screen="views"], [data-screen="more"], [data-screen="item"], [data-screen="signin"]')).toHaveCount(0);
  // no settings live here (they are on Settings and Profile)
  await expect(page.getByRole('combobox')).toHaveCount(0);
  await expect(page.getByRole('checkbox')).toHaveCount(0);
  await expect(page.getByRole('heading', { name: /Appearance|Start page|Home tiles/ })).toHaveCount(0);
  // then This build and Install
  const device = page.getByRole('list', { name: 'This device' }).getByRole('button');
  await expect(device).toHaveText([/This build/, /Install on a device/]);
  await page.locator('[data-screen="github"]').click();
  await expect(page).toHaveURL(/\/github$/);
});

test('Tickets and Codex rows open Views preset by kind, and light their own menu entry', async ({ page }) => {
  await openShell(page, '/more');
  await page.getByRole('button', { name: 'Codex', exact: true }).click();
  await expect(page).toHaveURL(/\/views\?kind=article$/);
  const nav = await openMenu(page);
  await expect(nav.locator('a[aria-current="page"]')).toHaveAttribute('data-menu', 'codex');
});

test('the old /index address lands on All screens without a history step', async ({ page }) => {
  await openShell(page, '/');
  await page.goto('/index');
  await expect(page).toHaveURL(/\/more$/);
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('All screens');
  await page.goBack();
  await expect(page).toHaveURL(/\/$/);
});

test('g i opens All screens, and the menu entry is named All screens', async ({ page }) => {
  await openShell(page, '/');
  await page.locator('body').click({ position: { x: 1, y: 1 } });
  await page.keyboard.press('g');
  await page.keyboard.press('i');
  await expect(page).toHaveURL(/\/more$/);
  const nav = await openMenu(page);
  await expect(nav.getByRole('link', { name: 'All screens' })).toHaveAttribute('aria-current', 'page');
  await expect(nav.getByRole('link', { name: 'More', exact: true })).toHaveCount(0);
});

test('the rows are big, named and wear the saved theme', async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem('flynnos.appearance', JSON.stringify({ v: 1, theme: 'amber-bbs', size: 'largest', motion: 'full' }));
  });
  await openShell(page, '/more');
  expect(await page.evaluate(() => document.documentElement.getAttribute('data-theme'))).toBe('amber-bbs');
  expect(await page.evaluate(() => getComputedStyle(document.body).backgroundColor)).toBe('rgb(12, 8, 3)');
  const wide = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  expect(wide).toBeLessThanOrEqual(1);
  const targets = await page.getByRole('main').getByRole('button').all();
  expect(targets.length).toBe(NAMES.length + 2);
  for (const t of targets) {
    await t.scrollIntoViewIfNeeded();
    const box = await t.boundingBox();
    expect(box?.height ?? 0).toBeGreaterThanOrEqual(44);
    expect(box?.width ?? 0).toBeGreaterThanOrEqual(44);
    expect((await t.innerText()).trim().length).toBeGreaterThan(0);
  }
});

test('the start page is chosen on this device, opens once per load, and Home still works', async ({ page }) => {
  await openShell(page, '/settings');
  const pick = page.getByRole('combobox', { name: 'Start page' });
  await expect(pick).toHaveValue('home');
  expect((await pick.boundingBox())?.height ?? 0).toBeGreaterThanOrEqual(44);
  // no generic Views: Flynn wants it gone everywhere (FT-541 audit)
  await expect(pick.locator('option[value="views"]')).toHaveCount(0);
  await expect(pick.locator('option', { hasText: /^Views$/ })).toHaveCount(0);
  await pick.selectOption('security');
  await expect(pick).toHaveValue('security');
  expect(JSON.parse((await page.evaluate((k) => localStorage.getItem(k), KEY)) ?? '{}').view).toBe('security');
  // the bare address now opens Security
  await page.goto('/');
  await expect(page).toHaveURL(/\/security$/);
  // tapping Home afterwards is not sent back
  await (await openMenu(page)).getByRole('link', { name: 'Home' }).click();
  await expect(page).toHaveURL(/\/$/);
  await expect(page.getByRole('main')).toBeVisible();
  await expect(page).toHaveURL(/\/$/);
  // a link to another screen is never redirected
  await page.goto('/search');
  await expect(page).toHaveURL(/\/search$/);
});

test('the redirect adds no history entry, and only the bare address is redirected', async ({ page }) => {
  await page.addInitScript((k) => localStorage.setItem(k, JSON.stringify({ v: 1, view: 'security' })), KEY);
  await openShell(page, '/');
  await expect(page).toHaveURL(/\/security$/);
  // back does not return to the bare address (it replaced the entry)
  await page.goBack();
  expect(page.url()).not.toMatch(/\/$/);
  // an address with a query is a link to somewhere, never redirected
  await page.goto('/?sheet=x');
  await expect(page.getByRole('main')).toBeVisible();
  await expect(page).toHaveURL(/\/\?sheet=x$/);
});

for (const [name, value] of [
  ['the old index page', JSON.stringify({ v: 1, view: 'index' })],
  ['the generic Views screen (only Tickets and Codex open it)', JSON.stringify({ v: 1, view: 'views' })],
  ['a single item', JSON.stringify({ v: 1, view: 'item' })],
  ['an unknown name', JSON.stringify({ v: 1, view: 'nowhere' })],
  ['text that is not JSON', 'not json at all'],
  ['a bare string', JSON.stringify('security')],
]) {
  test(`a stored start page of ${name} falls back to Home`, async ({ page }) => {
    await page.addInitScript(([k, v]) => localStorage.setItem(k, v), [KEY, value]);
    await openShell(page, '/');
    await expect(page).toHaveURL(/\/$/);
    await page.goto('/settings');
    await expect(page.getByRole('combobox', { name: 'Start page' })).toHaveValue('home');
  });
}

test('a bad stored start page falls back to Home', async ({ page }) => {
  await page.addInitScript((k) => localStorage.setItem(k, JSON.stringify({ v: 1, view: 'signin' })), KEY);
  await openShell(page, '/');
  await expect(page).toHaveURL(/\/$/);
  await page.goto('/settings');
  await expect(page.getByRole('combobox', { name: 'Start page' })).toHaveValue('home');
});
