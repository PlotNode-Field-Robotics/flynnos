import { expect, openShell, test } from './fixtures';
import type { MockItem } from './mockapi';

// Portal stage 5: the registry and the Views screen (list and table). The
// server is the mock in mockapi.ts: /registry says which kinds and views
// exist, /index holds the rows. Every row is synthetic.

const T0 = 1_760_000_000_000;

const ids = (page: import('@playwright/test').Page) => page.locator('[data-row] [data-col="id"]').allTextContents();

test('the kinds with items are offered, and a kind opens in its default layout', async ({ page }) => {
  await openShell(page, '/views');
  await expect(page.getByRole('heading', { name: 'Views' })).toBeVisible();
  const kind = page.getByRole('combobox', { name: 'Kind' });
  // epics have no items on this device, so they are not offered
  await expect(kind.locator('option')).toHaveText(['Tasks (2)', 'Codex articles (1)']);
  const table = page.getByRole('table', { name: 'Tasks, table' });
  await expect(table).toBeVisible();
  // newest change first (the view's own sort)
  await expect.poll(() => ids(page)).toEqual(['FT-2', 'FT-1']);
  await expect(page.getByRole('link', { name: 'FT-1', exact: true })).toHaveAttribute('href', '/i/FT-1');
  await expect(page.getByRole('link', { name: 'Change the synthetic generator oil' })).toHaveAttribute('href', '/i/FT-1');
  await expect(page.locator('[data-views-footer]')).toContainText('2 of 2 tasks');
});

test('a layout the page cannot draw is not offered; the others switch (and a kind with a status list gets the board)', async ({ page }) => {
  await openShell(page, '/views');
  const group = page.getByRole('group', { name: 'Layout' });
  // the registry also lists a gallery layout: skipped. The board is the page's own, offered for a kind with a status list.
  await expect(group.getByRole('button')).toHaveText(['Table', 'List', 'Board']);
  await expect(group.getByRole('button', { name: 'Table' })).toHaveAttribute('aria-pressed', 'true');
  await group.getByRole('button', { name: 'List' }).click();
  const list = page.getByRole('list', { name: 'Tasks, list' });
  await expect(list).toBeVisible();
  const first = list.getByRole('listitem').first();
  await expect(first).toContainText('Replace the synthetic porch light');
  await expect(first).toContainText('FT-2');
  await expect(first).toContainText('doing');
  await expect(first.getByRole('link')).toHaveAttribute('href', '/i/FT-2');
  await expect(page).toHaveURL(/view=list/);
});

test('another kind opens in the layout the registry gives it', async ({ page }) => {
  await openShell(page, '/views');
  await page.getByRole('combobox', { name: 'Kind' }).selectOption('article');
  const list = page.getByRole('list', { name: 'Codex articles, list' });
  await expect(list).toBeVisible();
  await expect(list.getByRole('listitem')).toHaveCount(1);
  await expect(list.getByRole('listitem').first()).toContainText('Synthetic generator manual notes');
  // one layout only: no layout buttons
  await expect(page.getByRole('group', { name: 'Layout' })).toHaveCount(0);
  await expect(page).toHaveURL(/kind=article/);
});

test('filters and the words narrow the rows, and nothing matching says so', async ({ page }) => {
  await openShell(page, '/views');
  await expect.poll(() => ids(page)).toEqual(['FT-2', 'FT-1']);
  await page.getByRole('combobox', { name: 'Status' }).selectOption('open');
  await expect.poll(() => ids(page)).toEqual(['FT-1']);
  await expect(page.locator('[data-views-footer]')).toContainText('1 of 2 tasks');
  await page.getByRole('combobox', { name: 'Status' }).selectOption('');
  await page.getByRole('combobox', { name: 'Tags' }).selectOption('house');
  await expect.poll(() => ids(page)).toEqual(['FT-2']);
  await page.getByRole('combobox', { name: 'Tags' }).selectOption('');
  await page.getByRole('searchbox', { name: 'Search these' }).fill('zzzz');
  await expect(page.getByText('Nothing matches')).toBeVisible();
  await page.getByRole('button', { name: 'Clear the filters' }).click();
  await expect.poll(() => ids(page)).toEqual(['FT-2', 'FT-1']);
});

test('the table sorts by a column heading, both ways', async ({ page }) => {
  await openShell(page, '/views');
  await expect.poll(() => ids(page)).toEqual(['FT-2', 'FT-1']);
  const title = page.getByRole('columnheader', { name: /Title/ });
  await title.getByRole('button').click();
  await expect(title).toHaveAttribute('aria-sort', 'ascending');
  await expect.poll(() => ids(page)).toEqual(['FT-1', 'FT-2']);
  await title.getByRole('button').click();
  await expect(title).toHaveAttribute('aria-sort', 'descending');
  await expect.poll(() => ids(page)).toEqual(['FT-2', 'FT-1']);
  // tags cannot be sorted: a label, not a button
  await expect(page.getByRole('columnheader', { name: 'Tags' }).getByRole('button')).toHaveCount(0);
  // the sort box does the same job (the way to sort in a list)
  await page.getByRole('combobox', { name: 'Sort by' }).selectOption('id');
  await page.getByRole('button', { name: /Descending|Ascending/ }).click();
  await expect(page).toHaveURL(/sort=id/);
});

test('the address carries the choices, and a reload comes back to them', async ({ page }) => {
  await openShell(page, '/views?kind=task&view=list&status=doing');
  const list = page.getByRole('list', { name: 'Tasks, list' });
  await expect(list.getByRole('listitem')).toHaveCount(1);
  await expect(list.getByRole('listitem').first()).toContainText('FT-2');
  await expect(page.getByRole('combobox', { name: 'Status' })).toHaveValue('doing');
});

test('five thousand rows are not five thousand elements', async ({ page }) => {
  const items: MockItem[] = Array.from({ length: 5000 }, (_, k) => ({
    id: `FT-${k + 1}`,
    kind: 'task',
    title: `Synthetic task ${k + 1}`,
    status: k % 2 ? 'open' : 'doing',
    tags: [],
    updated: T0 + k * 1000,
    v: 'v:1',
    seq: k + 3,
  }));
  await openShell(page, '/views', { items, head: 5002, pageSize: 1000 });
  await expect(page.locator('[data-views-footer]')).toContainText('5000 of 5000 tasks');
  const rendered = await page.locator('[data-row]').count();
  expect(rendered).toBeGreaterThan(0);
  expect(rendered).toBeLessThan(80);
  // newest first: FT-5000 on top; scroll far down and a row from there is drawn
  await expect(page.getByRole('link', { name: 'FT-5000', exact: true })).toBeVisible();
  await page.locator('[data-virtual="table"]').evaluate((el) => {
    el.scrollTop = 48 * 4000;
  });
  await expect(page.getByRole('link', { name: 'FT-1000', exact: true })).toBeVisible();
  expect(await page.locator('[data-row]').count()).toBeLessThan(80);
  await expect(page.getByRole('link', { name: 'FT-5000', exact: true })).toHaveCount(0);
});

test('every control is at least 44 px tall', async ({ page }) => {
  await openShell(page, '/views');
  await expect(page.getByRole('table', { name: 'Tasks, table' })).toBeVisible();
  const heights = await page
    .locator('main select, main input[type="search"], main .seg-btn, main .hbtn, main [data-row] a, main .pick')
    .evaluateAll((els) => els.map((e) => [e.getAttribute('aria-label') ?? e.textContent ?? '', e.getBoundingClientRect().height] as const));
  expect(heights.length).toBeGreaterThan(8);
  for (const [name, h] of heights) expect(h, name).toBeGreaterThanOrEqual(43.5);
});

test('with no registry from the server and none saved, plain views still draw the rows', async ({ page }) => {
  await openShell(page, '/views', { registryStatus: 501, registry: { error: 'not_implemented' } });
  await expect(page.locator('[data-views-source="basic"]')).toBeVisible();
  await expect(page.getByRole('combobox', { name: 'Kind' }).locator('option')).toHaveText(['Article (1)', 'Task (2)']);
  await page.getByRole('combobox', { name: 'Kind' }).selectOption('task');
  await expect(page.getByRole('table', { name: 'Task, table' })).toBeVisible();
  await expect.poll(() => ids(page)).toEqual(['FT-2', 'FT-1']);
});

test('with no registry and no items there is nothing to draw, and it says so', async ({ page }) => {
  await openShell(page, '/views', { registryStatus: 501, registry: { error: 'not_implemented' }, items: [] });
  await expect(page.getByText('Nothing to show yet')).toBeVisible();
  await expect(page.locator('[data-row]')).toHaveCount(0);
});

test('offline, the last good registry is used and the rows still show', async ({ page }) => {
  const state = await openShell(page, '/views');
  await expect.poll(() => ids(page)).toEqual(['FT-2', 'FT-1']);
  await expect(page.locator('[data-views-source]')).toHaveCount(0);
  // the server answers 503 to the registry: the saved copy is used (its labels, not plain ones)
  state.registryStatus = 503;
  await page.reload();
  await expect(page.locator('[data-views-source="saved"]')).toBeVisible();
  await expect(page.getByRole('table', { name: 'Tasks, table' })).toBeVisible();
  await expect.poll(() => ids(page)).toEqual(['FT-2', 'FT-1']);
  // and when the request cannot even be made
  await page.route('**/api/v1/registry', (r) => r.abort());
  await page.reload();
  await expect(page.locator('[data-views-source="saved"]')).toBeVisible();
  await expect(page.getByRole('combobox', { name: 'Kind' }).locator('option')).toHaveText(['Tasks (2)', 'Codex articles (1)']);
  await expect.poll(() => ids(page)).toEqual(['FT-2', 'FT-1']);
});

test('a refresh of the index in the background keeps the scroll place', async ({ page }) => {
  const items: MockItem[] = Array.from({ length: 600 }, (_, k) => ({
    id: `FT-${k + 1}`,
    kind: 'task',
    title: `Synthetic task ${k + 1}`,
    status: 'open',
    tags: [],
    updated: T0 + k * 1000,
    v: 'v:1',
    seq: k + 3,
  }));
  const state = await openShell(page, '/views', { items, head: 602 });
  await expect(page.locator('[data-views-footer]')).toContainText('600 of 600 tasks');
  const scroller = page.locator('[data-virtual="table"]');
  await scroller.evaluate((el) => {
    el.scrollTop = 48 * 300;
  });
  // newest first: row 300 is FT-300
  const row = page.getByRole('link', { name: 'Synthetic task 300', exact: true });
  await expect(row).toBeVisible();
  const before = await scroller.evaluate((el) => el.scrollTop);
  expect(before).toBeGreaterThan(0);
  // a change arrives for a row in view; the index refreshes in the background
  state.items[299] = { ...state.items[299]!, title: 'Synthetic task 300 renamed', seq: 603 };
  state.head = 603;
  await page.evaluate(() => window.dispatchEvent(new Event('online')));
  await expect(page.getByRole('link', { name: 'Synthetic task 300 renamed', exact: true })).toBeVisible();
  expect(await scroller.evaluate((el) => el.scrollTop)).toBe(before);
  // a different search is a different set of rows: back to the top
  await page.getByRole('searchbox', { name: 'Search these' }).fill('task 59');
  await expect.poll(() => scroller.evaluate((el) => el.scrollTop)).toBe(0);
});

test('an address with a sort or a filter the view cannot offer is clamped', async ({ page }) => {
  await openShell(page, '/views?kind=task&sort=tags&dir=desc&status=no-such-status');
  // tags cannot be sorted: the view's own sort (newest first) applies
  await expect.poll(() => ids(page)).toEqual(['FT-2', 'FT-1']);
  // a status nothing has is dropped, not a page with no rows
  await expect(page.getByRole('combobox', { name: 'Status' })).toHaveValue('');
  await expect(page.getByRole('combobox', { name: 'Sort by' })).toHaveValue('updated');
});

test('a kind the server adds shows up with no change to the page', async ({ page }) => {
  const state = await openShell(page, '/views', {
    items: [{ id: 'WID-1', kind: 'widget', title: 'Synthetic widget', status: 'new', tags: [], updated: T0, v: 'v:1', seq: 3 }],
  });
  // not in the registry yet: nothing of that kind is offered
  await expect(page.getByText('Views are not available')).toHaveCount(0);
  expect(state.calls).toContain('GET /registry');
  // the registry gains the kind (a data edit on the server); a fresh visit shows it
  const reg = state.registry as { kinds: unknown[] };
  reg.kinds.push({
    name: 'widget',
    prefix: 'WID',
    label: 'Widgets',
    singular: 'widget',
    accent: 'up',
    default_view: 'list',
    views: [
      { id: 'list', label: 'List', layout: 'list', columns: ['title', 'status'], sort: null, filters: [] },
    ],
    fields: [],
  });
  await page.goto('/views');
  await expect(page.getByRole('combobox', { name: 'Kind' })).toHaveValue('widget');
  await expect(page.getByRole('list', { name: 'Widgets, list' }).getByRole('listitem')).toHaveCount(1);
});
