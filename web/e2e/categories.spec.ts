import type { Page } from '@playwright/test';
import { expect, openShell, test } from './fixtures';
import { CATEGORIES, type MockItem } from './mockapi';

// Ticket categories in the Portal (FT-685): the Categories page, every live
// category in the New ticket form and the Area filter, and hidden ones left
// out. What needs a passkey is in categories.chromium.spec.ts. Synthetic rows.

const T0 = 1_760_000_000_000;
const row = (n: number, title: string, over: Partial<MockItem> = {}): MockItem => ({
  id: `FT-${n}`,
  kind: 'task',
  title,
  status: 'open',
  tags: [],
  updated: T0 + n,
  v: 'v:1',
  seq: n,
  ...over,
});
const items = () => [
  row(11, 'Water the synthetic tomatoes', { category: 'home', category_label: 'Home' }),
  row(12, 'Sort the synthetic attic', { category: 'home.attic', category_label: 'Attic', area_label: 'Home' }),
];
const wide = (page: Page) => (page.viewportSize()?.width ?? 0) >= 1100;
const openPage = (page: Page) => openShell(page, '/categories', { categories: CATEGORIES() });
const cat = (page: Page, code: string) => page.locator(`[data-category="${code}"]`);
const note = (page: Page) => page.locator('[data-categories-note]');
const plans = (state: { commands: { mode: string; ops?: unknown[] }[] }) => state.commands.filter((c) => c.mode === 'plan').map((c) => c.ops);

test('areas, their sub-categories and open counts are listed; hidden ones are folded away', async ({ page }) => {
  await openPage(page);
  await expect(page.getByRole('heading', { name: 'Categories', level: 1 }).last()).toBeVisible();
  // an area counts what is under it too, hidden or not: 2 + 3 + 0 + 1
  await expect(cat(page, 'home').locator('[data-count]')).toHaveText('6 open');
  await expect(cat(page, 'home.garden').locator('[data-count]')).toHaveText('3 open');
  await expect(page.locator('[data-unsorted]')).toContainText('4 open');
  await expect(cat(page, 'home.attic')).toBeHidden();
  await page.getByText('Hidden (3)').click();
  await expect(cat(page, 'home.attic')).toBeVisible();
  // a sub under a hidden area waits for its area
  await expect(page.getByText('With Sails. Show the area first')).toBeVisible();
  await expect(page.getByRole('button', { name: 'Show Sails again' })).toHaveCount(0);
  const over = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  expect(over).toBeLessThanOrEqual(0);
});

test('a sub-category is added by its name alone: the code is made from it, and a taken one is said plainly', async ({ page }) => {
  const state = await openPage(page);
  await page.getByRole('button', { name: 'Add sub-category to Home' }).click();
  const box = page.locator('[data-add-category]');
  const name = box.getByLabel('Sub-category name');
  const code = box.locator('[data-category-code]');
  const add = box.getByRole('button', { name: 'Add', exact: true });
  await expect(name).toBeFocused();
  await expect(add).toBeDisabled();
  await name.fill('Garden');
  await expect(code).toContainText('already uses this code');
  await expect(add).toBeDisabled();
  await name.fill('Attic');
  await expect(code).toContainText('is hidden. Show it again');
  await expect(add).toBeDisabled();
  await name.fill('&&');
  await expect(code).toContainText('at least one letter');
  await name.fill('  Café & Kitchen ');
  await expect(code).toHaveText('Code: home.cafe-kitchen');
  await name.press('Enter');
  await expect(note(page)).toContainText('“Café & Kitchen” added under Home');
  await expect(cat(page, 'home.cafe-kitchen')).toBeVisible();
  expect(plans(state)).toEqual([[{ op: 'add_category', code: 'home.cafe-kitchen', label: 'Café & Kitchen' }]]);
  expect(state.ownerApplied).toEqual([]);
});

test('rename pins the version and keeps the code; hiding and showing a sub-category needs no passkey', async ({ page }) => {
  const state = await openPage(page);
  await page.getByRole('button', { name: 'Rename Garden' }).click();
  await page.getByLabel('New name for Garden').fill('Yard');
  await page.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(note(page)).toContainText('Renamed to “Yard”');
  await expect(cat(page, 'home.garden')).toContainText('Yard');

  await page.getByRole('button', { name: 'Hide Roof' }).click();
  await expect(note(page)).toContainText('“Roof” is hidden');
  await page.getByText('Hidden (4)').click();
  await page.getByRole('button', { name: 'Show Roof again' }).click();
  await expect(note(page)).toContainText('“Roof” is back');
  await expect(page.locator('[data-area="home"]').locator('[data-category="home.roof"]')).toBeVisible();
  expect(plans(state)).toEqual([
    [{ op: 'update', id: 'CAT-2', expected_version: 'v:1', set: { label: 'Yard' } }],
    [{ op: 'archive_category', code: 'home.roof' }],
    [{ op: 'unarchive_category', code: 'home.roof' }],
  ]);
});

test('a rename of a category that changed meanwhile says so and writes nothing', async ({ page }) => {
  const state = await openPage(page);
  await page.getByRole('button', { name: 'Rename Garden' }).click();
  state.categories!.find((c) => c.code === 'home.garden')!.v = 'v:9';
  await page.getByLabel('New name for Garden').fill('Yard');
  await page.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(page.getByRole('alert')).toContainText('changed since the page was read');
  expect(state.commands.some((c) => c.mode === 'apply')).toBe(false);
});

test('a list that cannot be read says so and shows nothing made up', async ({ page }) => {
  await openShell(page, '/categories');
  await expect(page.getByRole('alert')).toContainText('Cannot load the categories');
  await expect(page.locator('[data-category]')).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Add area' })).toHaveCount(0);
});

test('the Tickets screen links to Categories', async ({ page }) => {
  await openShell(page, '/views?kind=task', { items: items(), head: 30, categories: CATEGORIES() });
  if (wide(page)) await page.locator('[data-tickets-more-open]').click();
  else {
    await page.locator('[data-filters-open]').click();
    await page.getByRole('dialog', { name: 'Filters' }).locator('.fmore summary').click();
  }
  await page.locator('[data-categories-link]').click();
  await expect(page).toHaveURL(/\/categories$/);
  await expect(cat(page, 'shop')).toBeVisible();
});

test('the Area filter offers every live category, and a hidden one only while a ticket here is in it', async ({ page }) => {
  await openShell(page, '/views?kind=task', { items: items(), head: 30, categories: CATEGORIES() });
  if (!wide(page)) {
    await page.locator('[data-filters-open]').click();
    const area = page.getByRole('dialog', { name: 'Filters' }).getByRole('group', { name: 'Area' });
    await expect(area.getByRole('button', { name: 'Workshop', exact: true })).toBeVisible();
    await expect(area.getByRole('button', { name: 'Boats', exact: true })).toHaveCount(0);
    return;
  }
  const opts = page.getByRole('combobox', { name: 'Area' }).locator('option');
  await expect(opts).toHaveText(['All', 'Home', 'Attic', 'Garden', 'Roof', 'Workshop']);
});

test('the New ticket form offers every live category and adds one without losing what was typed', async ({ page }) => {
  const state = await openShell(page, '/views?kind=task', { items: items(), head: 30, categories: CATEGORIES() });
  await page.getByRole('button', { name: 'New ticket' }).click();
  const form = page.locator('[data-new-ticket]');
  const pick = form.getByRole('combobox', { name: /^Category/ });
  await expect(pick.locator('option[value="shop"]')).toHaveCount(1);
  // the hidden one is not offered, though a ticket on this device is in it
  await expect(pick.locator('option[value="home.attic"]')).toHaveCount(0);
  const subject = form.getByRole('textbox', { name: /^Subject/ });
  await subject.fill('Fix the synthetic gate');
  await form.locator('[data-new-category]').click();
  const box = form.locator('[data-add-category]');
  // Escape shuts this box alone
  await box.getByLabel('Area name').press('Escape');
  await expect(box).toHaveCount(0);
  await expect(subject).toHaveValue('Fix the synthetic gate');
  await form.locator('[data-new-category]').click();
  await box.getByLabel('Where').selectOption('home');
  await box.getByLabel('Sub-category name').fill('Fences');
  // Enter adds the category, it does not create the ticket
  await box.getByLabel('Sub-category name').press('Enter');
  await expect(box).toHaveCount(0);
  await expect(pick).toHaveValue('home.fences');
  await expect(subject).toHaveValue('Fix the synthetic gate');
  await form.getByRole('button', { name: 'Create' }).click();
  await expect.poll(() => plans(state)).toEqual([
    [{ op: 'add_category', code: 'home.fences', label: 'Fences' }],
    [{ op: 'create', kind: 'task', fields: { subject: 'Fix the synthetic gate', category: 'home.fences' } }],
  ]);
});

test('a category added in the form is picked even when the list cannot be read again', async ({ page }) => {
  await openShell(page, '/views?kind=task', { items: items(), head: 30, categories: CATEGORIES() });
  await page.getByRole('button', { name: 'New ticket' }).click();
  const form = page.locator('[data-new-ticket]');
  await form.locator('[data-new-category]').click();
  const box = form.locator('[data-add-category]');
  await box.getByLabel('Where').selectOption('home');
  await box.getByLabel('Sub-category name').fill('Fences');
  await page.route('**/api/v1/categories', (r) => r.fulfill({ status: 503, json: { error: 'unavailable' } }));
  await box.getByRole('button', { name: 'Add', exact: true }).click();
  await expect(box).toHaveCount(0);
  const pick = form.getByRole('combobox', { name: /^Category/ });
  await expect(pick).toHaveValue('home.fences');
  await expect(pick.locator('option:checked')).toHaveText('Fences');
});

test('an area is not asked about when the latest list cannot be read', async ({ page }) => {
  await openPage(page);
  await expect(cat(page, 'home')).toBeVisible();
  await page.route('**/api/v1/categories', (r) => r.fulfill({ status: 503, json: { error: 'unavailable' } }));
  await page.getByRole('button', { name: 'Hide Home' }).click();
  await expect(page.getByText('Cannot read the latest list, so nothing was hidden')).toBeVisible();
  await expect(page.getByRole('group', { name: 'Hide Home' })).toHaveCount(0);
});

test('a lost answer to a sub-category change is not called nothing written', async ({ page }) => {
  const state = await openPage(page);
  state.loseAnswer.add('archive_category');
  await page.getByRole('button', { name: 'Hide Roof' }).click();
  await expect(page.locator('[data-categories-problem]')).toContainText('it is not known if this was done');
  await expect(page.locator('[data-area="home"] [data-category="home.roof"]')).toHaveCount(0);
});

test('a hidden sub-category whose area has no record is listed, with no Show again', async ({ page }) => {
  await openShell(page, '/categories', { categories: [...CATEGORIES(), { id: 'CAT-9', v: 'v:1', code: 'barn.loft', label: 'Loft', open: 1 }] });
  await page.getByText('Hidden (4)').click();
  await expect(cat(page, 'barn.loft')).toContainText('Loft');
  await expect(page.getByText('Its area has no record')).toBeVisible();
  await expect(page.getByRole('button', { name: 'Show Loft again' })).toHaveCount(0);
});

test('with no list from the server the form and the filter work from the tickets on this device', async ({ page }) => {
  await openShell(page, '/views?kind=task', { items: items(), head: 30 });
  await page.getByRole('button', { name: 'New ticket' }).click();
  const form = page.locator('[data-new-ticket]');
  await expect(form.getByRole('combobox', { name: /^Category/ }).locator('option[value="home"]')).toHaveCount(1);
  await expect(form.locator('[data-new-category]')).toHaveCount(0);
});

test('a ticket page picks its category from the live ones the server sent', async ({ page }) => {
  await openShell(page, '/i/FT-27');
  const main = page.locator('[data-item-area], main').last();
  await main.getByRole('button', { name: 'Edit Category' }).click();
  const pick = main.getByRole('combobox', { name: 'Category' });
  await expect(pick).toHaveValue('synthetic.power');
  await expect(pick.locator('option')).toHaveText(['(not set)', 'Synthetic', 'Synthetic › Synthetic Power']);
});

test('an open count opens those tickets, an area with its sub-categories (FT-1677)', async ({ page }) => {
  const rows = [...items(), row(13, 'Oil the synthetic lathe', { category: 'shop', category_label: 'Workshop' }), row(14, 'File the synthetic thing')];
  await openShell(page, '/categories', { items: rows, head: 30, categories: CATEGORIES() });
  await expect(cat(page, 'home.roof').getByRole('link')).toHaveCount(0);
  await cat(page, 'home').getByRole('link', { name: '6 open' }).click();
  await expect(page).toHaveURL(/\/views\?kind=task&category=home\.\*/);
  const main = page.getByRole('main');
  await expect(main.getByText('Water the synthetic tomatoes')).toBeVisible();
  await expect(main.getByText('Sort the synthetic attic')).toBeVisible();
  await expect(main.getByText('Oil the synthetic lathe')).toHaveCount(0);
  await page.goBack();
  await page.locator('[data-unsorted]').getByRole('link', { name: '4 open' }).click();
  await expect(main.getByText('File the synthetic thing')).toBeVisible();
  await expect(main.getByText('Water the synthetic tomatoes')).toHaveCount(0);
});
