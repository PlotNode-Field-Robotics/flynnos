import { readFileSync, readdirSync } from 'node:fs';
import { expect, openShell, test } from './fixtures';

// FT-53: the index screen lists every screen as a card, built from the
// router's own list, and each device can choose its own start page (kept in
// this browser only, like Appearance).

// the labels come from the screen files themselves (web/src/screens), so a new screen needs no edit here
const NAMES = readdirSync(new URL('../src/screens/', import.meta.url))
  .filter((f) => f.endsWith('.json'))
  .map((f) => JSON.parse(readFileSync(new URL(`../src/screens/${f}`, import.meta.url), 'utf8')) as { order: number; label?: string })
  .filter((d) => d.label !== undefined)
  .sort((a, b) => a.order - b.order)
  .map((d) => d.label as string);
const KEY = 'flynnos.start';

test('every screen is a card, and a card opens its screen', async ({ page }) => {
  await openShell(page, '/index');
  await expect(page.getByRole('heading', { name: 'All screens' })).toBeVisible();
  const cards = page.getByRole('list', { name: 'Screens' }).getByRole('listitem');
  await expect(cards).toHaveCount(NAMES.length);
  await expect(cards.locator('.name')).toHaveText(NAMES);
  // sign-in, enrol, an item and the index itself are not cards
  await expect(page.locator('[data-screen="signin"], [data-screen="item"], [data-screen="index"]')).toHaveCount(0);
  await page.locator('[data-screen="github"]').click();
  await expect(page).toHaveURL(/\/github$/);
});

test('it is reachable from More', async ({ page }) => {
  await openShell(page, '/more');
  await page.getByRole('button', { name: /All screens/ }).click();
  await expect(page).toHaveURL(/\/index$/);
  await expect(page.getByRole('navigation', { name: /Main/ }).first()).toBeVisible();
});

test('the cards and start buttons are big, named and wear the saved theme', async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem('flynnos.appearance', JSON.stringify({ v: 1, theme: 'amber-bbs', size: 'largest', motion: 'full' }));
  });
  await openShell(page, '/index');
  expect(await page.evaluate(() => document.documentElement.getAttribute('data-theme'))).toBe('amber-bbs');
  expect(await page.evaluate(() => getComputedStyle(document.body).backgroundColor)).toBe('rgb(12, 8, 3)');
  const wide = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  expect(wide).toBeLessThanOrEqual(1);
  const targets = [...(await page.locator('[data-screen]').all()), ...(await page.locator('[data-start-pin]').all())];
  expect(targets.length).toBe(NAMES.length * 2);
  for (const t of targets) {
    await t.scrollIntoViewIfNeeded();
    const box = await t.boundingBox();
    expect(box?.height ?? 0).toBeGreaterThanOrEqual(44);
    expect(box?.width ?? 0).toBeGreaterThanOrEqual(44);
    expect(((await t.getAttribute('aria-label')) ?? (await t.innerText())).trim().length).toBeGreaterThan(0);
  }
});

test('the start page is chosen on this device, opens once per load, and Home still works', async ({ page }) => {
  await openShell(page, '/more');
  const pick = page.getByRole('combobox', { name: 'Start page' });
  await expect(pick).toHaveValue('home');
  expect((await pick.boundingBox())?.height ?? 0).toBeGreaterThanOrEqual(44);
  await pick.selectOption('security');
  await expect(pick).toHaveValue('security');
  expect(JSON.parse((await page.evaluate((k) => localStorage.getItem(k), KEY)) ?? '{}').view).toBe('security');
  // the bare address now opens Security
  await page.goto('/');
  await expect(page).toHaveURL(/\/security$/);
  // tapping Home afterwards is not sent back
  await page.getByRole('link', { name: 'Home' }).first().click();
  await expect(page).toHaveURL(/\/$/);
  await expect(page.getByRole('main')).toBeVisible();
  await expect(page).toHaveURL(/\/$/);
  // a link to another screen is never redirected
  await page.goto('/search');
  await expect(page).toHaveURL(/\/search$/);
});

test('the index can set the start page too', async ({ page }) => {
  await openShell(page, '/index');
  await page.getByRole('button', { name: 'Make start: Capture' }).click();
  await expect(page.getByRole('button', { name: 'Start page: Capture' })).toHaveAttribute('aria-pressed', 'true');
  await page.goto('/');
  await expect(page).toHaveURL(/\/capture$/);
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
  ['the index itself', JSON.stringify({ v: 1, view: 'index' })],
  ['a single item', JSON.stringify({ v: 1, view: 'item' })],
  ['an unknown name', JSON.stringify({ v: 1, view: 'nowhere' })],
  ['text that is not JSON', 'not json at all'],
  ['a bare string', JSON.stringify('security')],
]) {
  test(`a stored start page of ${name} falls back to Home`, async ({ page }) => {
    await page.addInitScript(([k, v]) => localStorage.setItem(k, v), [KEY, value]);
    await openShell(page, '/');
    await expect(page).toHaveURL(/\/$/);
    await page.goto('/more');
    await expect(page.getByRole('combobox', { name: 'Start page' })).toHaveValue('home');
  });
}

test('a bad stored start page falls back to Home', async ({ page }) => {
  await page.addInitScript((k) => localStorage.setItem(k, JSON.stringify({ v: 1, view: 'signin' })), KEY);
  await openShell(page, '/');
  await expect(page).toHaveURL(/\/$/);
  await page.goto('/more');
  await expect(page.getByRole('combobox', { name: 'Start page' })).toHaveValue('home');
});
