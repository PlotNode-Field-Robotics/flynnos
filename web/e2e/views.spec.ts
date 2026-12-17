import { expect, openShell, test } from './fixtures';
import { newRegistry, type MockItem } from './mockapi';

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
  // the registry also lists a map layout (not built): skipped. The board is the page's own, offered for a kind with a status list.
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
  await openShell(page, '/views?kind=task&view=table&sort=tags&dir=desc&status=no-such-status');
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

// ---- the calendar, gallery and timeline layouts ----
//
// The mock's rows: FT-1 changed on 2025-10-09, FT-2 on 2025-10-10 (tasks), and
// CDX-1 on 2025-10-11 (an article). Days are the fixed UTC day find.ts reads.

const DAY_MS = 86_400_000;

type Reg = { kinds: { views: unknown[] }[]; columns: unknown[] };

/** The mock registry with a view of each given layout (id = layout) added to the task kind. */
function registryWith(layouts: string[], columns = ['title', 'status', 'updated']) {
  const reg = newRegistry() as unknown as Reg;
  for (const l of layouts) {
    reg.kinds[0]!.views.push({
      id: l,
      label: l.charAt(0).toUpperCase() + l.slice(1),
      layout: l,
      columns,
      sort: { column: 'updated', dir: 'desc' },
      filters: ['status', 'tags'],
    });
  }
  return reg;
}

const all = ['timeline', 'calendar', 'gallery'];
const MONTH_NAMES = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'];

function manyItems(n: number, step: number): MockItem[] {
  return Array.from({ length: n }, (_, k) => ({
    id: `FT-${k + 1}`,
    kind: 'task',
    title: `Synthetic task ${k + 1}`,
    status: k % 2 ? 'open' : 'doing',
    tags: ['t1', 't2', 't3', 't4'],
    updated: T0 + k * step,
    v: 'v:1',
    seq: k + 3,
  }));
}

test('the layout buttons come from the view list, and the choice is kept in the address', async ({ page }) => {
  await openShell(page, '/views', { registry: registryWith(all) });
  const group = page.getByRole('group', { name: 'Layout' });
  await expect(group.getByRole('button')).toHaveText(['Table', 'List', 'Timeline', 'Calendar', 'Gallery', 'Board']);
  await group.getByRole('button', { name: 'Timeline' }).click();
  await expect(page).toHaveURL(/view=timeline/);
  await expect(page.getByRole('list', { name: 'Tasks, timeline' })).toBeVisible();
  await group.getByRole('button', { name: 'Gallery' }).click();
  await expect(page).toHaveURL(/view=gallery/);
  await expect(page.getByRole('list', { name: 'Tasks, gallery' })).toBeVisible();
  await group.getByRole('button', { name: 'Calendar' }).click();
  await expect(page).toHaveURL(/view=calendar/);
  await expect(page.getByRole('table', { name: 'Tasks, calendar' })).toBeVisible();
  // a reload comes back to each one
  for (const l of all) {
    await page.goto(`/views?kind=task&view=${l}`);
    await expect(group.getByRole('button', { name: l.charAt(0).toUpperCase() + l.slice(1) })).toHaveAttribute('aria-pressed', 'true');
  }
});

test('timeline: days newest first, each entry opens its item', async ({ page }) => {
  await openShell(page, '/views?kind=task&view=timeline', { registry: registryWith(all) });
  const list = page.getByRole('list', { name: 'Tasks, timeline' });
  await expect(list).toBeVisible();
  await expect(list.locator('h3[data-day]')).toHaveText([/2025-10-10\s+1 item/, /2025-10-09\s+1 item/]);
  await expect(list.locator('[data-entry]')).toHaveCount(2);
  await expect(list.locator('[data-entry="FT-2"]')).toHaveAttribute('href', '/i/FT-2');
  await expect(list.locator('[data-entry="FT-2"]')).toContainText('Replace the synthetic porch light');
  await expect(list.locator('[data-entry="FT-2"]')).toContainText('FT-2 · task · doing');
  // heading, entry, heading, entry; the headings are not links
  expect(await list.locator('[data-row] > *').evaluateAll((els) => els.map((e) => e.tagName))).toEqual(['H3', 'A', 'H3', 'A']);
});

test('timeline: the view sort turns the days round, the words and filters narrow it', async ({ page }) => {
  await openShell(page, '/views?kind=task&view=timeline&sort=updated&dir=asc', { registry: registryWith(all) });
  const list = page.getByRole('list', { name: 'Tasks, timeline' });
  await expect(list.locator('h3[data-day]')).toHaveText([/2025-10-09/, /2025-10-10/]);
  await page.getByRole('combobox', { name: 'Status' }).selectOption('doing');
  await expect(list.locator('h3[data-day]')).toHaveText([/2025-10-10/]);
  await page.getByRole('combobox', { name: 'Status' }).selectOption('');
  await page.getByRole('searchbox', { name: 'Search these' }).fill('generator oil');
  await expect(list.locator('[data-entry]')).toHaveText([/Change the synthetic generator oil/]);
});

test('timeline: several items on a day share one heading, and an item with no date is last under its own', async ({ page }) => {
  const items: MockItem[] = [
    { id: 'FT-1', kind: 'task', title: 'Synthetic one', status: 'open', tags: [], updated: T0, v: 'v:1', seq: 3 },
    { id: 'FT-2', kind: 'task', title: 'Synthetic two', status: 'open', tags: [], updated: T0 + 1000, v: 'v:1', seq: 4 },
    { id: 'FT-3', kind: 'task', title: 'Synthetic three', status: 'open', tags: [], updated: T0 + DAY_MS, v: 'v:1', seq: 5 },
    // no change time in the index
    { id: 'FT-4', kind: 'task', title: 'Synthetic undated', status: 'open', tags: [], updated: undefined as unknown as number, v: 'v:1', seq: 6 },
  ];
  await openShell(page, '/views?kind=task&view=timeline', { items, head: 6, registry: registryWith(all) });
  const list = page.getByRole('list', { name: 'Tasks, timeline' });
  await expect(list.locator('h3[data-day]')).toHaveText([/2025-10-10\s+1 item/, /2025-10-09\s+2 items/, /No date\s+1 item/]);
  await expect(list.locator('[data-entry]')).toHaveText([/Synthetic three/, /Synthetic two/, /Synthetic one/, /Synthetic undated/]);
});

test('timeline: the arrow keys step over the day headings', async ({ page }) => {
  await openShell(page, '/views?kind=task&view=timeline', { registry: registryWith(all) });
  const list = page.getByRole('list', { name: 'Tasks, timeline' });
  await list.locator('[data-entry="FT-2"]').focus();
  await page.keyboard.press('ArrowDown');
  await expect(list.locator('[data-entry="FT-1"]')).toBeFocused();
  await page.keyboard.press('ArrowUp');
  await expect(list.locator('[data-entry="FT-2"]')).toBeFocused();
});

test('timeline: five thousand items are a few dozen elements, and a refresh keeps the place', async ({ page }) => {
  // one item an hour: about 208 days, so about 5 200 entries with the headings
  const items = manyItems(5000, 3_600_000);
  const state = await openShell(page, '/views?kind=task&view=timeline', { items, head: 5002, pageSize: 1000, registry: registryWith(all) });
  await expect(page.locator('[data-views-footer]')).toContainText('5000 of 5000 tasks');
  const scroller = page.locator('[data-virtual="list"]');
  await expect(scroller.locator('[data-entry="FT-5000"]')).toBeVisible();
  expect(await page.locator('[data-row]').count()).toBeLessThan(80);
  await scroller.evaluate((el) => {
    el.scrollTop = 56 * 2000;
  });
  await expect.poll(() => scroller.locator('[data-entry]').count()).toBeGreaterThan(0);
  expect(await page.locator('[data-row]').count()).toBeLessThan(80);
  await expect(scroller.locator('[data-entry="FT-5000"]')).toHaveCount(0);
  // an entry in view is renamed by a background refresh: the place stays
  const before = await scroller.evaluate((el) => el.scrollTop);
  const id = (await scroller.locator('[data-entry]').first().getAttribute('data-entry'))!;
  const k = Number(id.slice(3)) - 1;
  state.items[k] = { ...state.items[k]!, title: 'Synthetic renamed entry', seq: 5003 };
  state.head = 5003;
  await page.evaluate(() => window.dispatchEvent(new Event('online')));
  await expect(scroller.locator(`[data-entry="${id}"]`)).toContainText('Synthetic renamed entry');
  expect(await scroller.evaluate((el) => el.scrollTop)).toBe(before);
  // other words are other rows: back to the top
  await page.getByRole('searchbox', { name: 'Search these' }).fill('task 49');
  await expect.poll(() => scroller.evaluate((el) => el.scrollTop)).toBe(0);
});

test('gallery: a card for each item with its title, kind, status and tags, and no picture', async ({ page }) => {
  await openShell(page, '/views?kind=task&view=gallery', { registry: registryWith(all) });
  const grid = page.getByRole('list', { name: 'Tasks, gallery' });
  await expect(grid).toBeVisible();
  const cards = grid.locator('[data-gallery-card]');
  // newest change first (the view's sort)
  await expect(cards).toHaveCount(2);
  await expect(cards.first()).toHaveAttribute('data-gallery-card', 'FT-2');
  await expect(cards.first()).toHaveAttribute('href', '/i/FT-2');
  await expect(cards.first()).toContainText('Replace the synthetic porch light');
  await expect(cards.first()).toContainText('FT-2 · task');
  await expect(cards.first()).toContainText('doing');
  await expect(cards.first()).toContainText('house');
  // the index holds no image: nothing here draws or mentions one
  await expect(page.locator('main img, main picture, main canvas, main svg image')).toHaveCount(0);
  await expect(grid.getByText(/image|photo|thumbnail|no picture/i)).toHaveCount(0);
  // another sort order reorders the cards
  await page.getByRole('combobox', { name: 'Sort by' }).selectOption('title');
  await expect(page.getByRole('combobox', { name: 'Sort by' })).toHaveValue('title');
  const flip = page.getByRole('button', { name: /Descending|Ascending/ });
  if ((await flip.getAttribute('aria-label'))?.startsWith('Descending')) await flip.click();
  // ascending by title: "Change ..." (FT-1) before "Replace ..." (FT-2)
  await expect(cards.first()).toHaveAttribute('data-gallery-card', 'FT-1');
  await flip.click();
  await expect(cards.first()).toHaveAttribute('data-gallery-card', 'FT-2');
});

test('gallery: the cards per row follow the width, and five thousand cards are windowed', async ({ page }) => {
  const items = manyItems(5000, 1000);
  await page.setViewportSize({ width: 1200, height: 900 });
  await openShell(page, '/views?kind=task&view=gallery', { items, head: 5002, pageSize: 1000, registry: registryWith(all) });
  await expect(page.locator('[data-views-footer]')).toContainText('5000 of 5000 tasks');
  const first = page.locator('[data-virtual="list"] [data-index="0"] [data-gallery-card]');
  await expect.poll(() => first.count()).toBeGreaterThanOrEqual(3);
  // three tags at most, the rest a count
  await expect(page.locator('[data-gallery-card="FT-5000"]')).toContainText('+1');
  expect(await page.locator('[data-gallery-card]').count()).toBeLessThan(150);
  await page.setViewportSize({ width: 390, height: 844 });
  await expect.poll(() => first.count()).toBe(1);
  const scroller = page.locator('[data-virtual="list"]');
  await scroller.evaluate((el) => {
    el.scrollTop = 144 * 2500;
  });
  await expect.poll(() => scroller.locator('[data-gallery-card]').count()).toBeGreaterThan(0);
  expect(await page.locator('[data-gallery-card]').count()).toBeLessThan(150);
  await expect(scroller.locator('[data-gallery-card="FT-5000"]')).toHaveCount(0);
});

test('calendar: the month grid is Monday first, each day has its count, and the month moves', async ({ page }) => {
  await openShell(page, '/views?kind=task&view=calendar&month=2025-10', { registry: registryWith(all) });
  const cal = page.locator('[data-calendar]');
  await expect(cal.getByRole('heading', { name: 'October 2025' })).toBeVisible();
  await expect(cal.locator('thead th')).toHaveText(['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun']);
  // 1 October 2025 is a Wednesday: two blanks, then the 1st
  await expect(cal.locator('tbody tr').first().locator('td')).toHaveCount(7);
  await expect(cal.locator('tbody tr').first().locator('td.blank')).toHaveCount(2);
  await expect(cal.locator('tbody tr').first().locator('button').first()).toHaveAttribute('data-day', '2025-10-01');
  await expect(cal.locator('button[data-day]')).toHaveCount(31);
  await expect(cal.locator('[data-day="2025-10-09"]')).toHaveAttribute('data-count', '1');
  await expect(cal.locator('[data-day="2025-10-09"]')).toHaveAccessibleName('9 October 2025, 1 item');
  await expect(cal.locator('[data-day="2025-10-10"]')).toHaveAttribute('data-count', '1');
  await expect(cal.locator('[data-day="2025-10-11"]')).toHaveAttribute('data-count', '0');
  // the dates are by last change, and the page says so
  await expect(page.locator('[data-cal-note]')).toContainText('Days are by last change.');
  await expect(page.locator('[data-cal-note]')).toContainText('2 items in October 2025.');
  // next and previous
  await cal.getByRole('button', { name: 'Next month' }).click();
  await expect(cal.getByRole('heading', { name: 'November 2025' })).toBeVisible();
  await expect(page).toHaveURL(/month=2025-11/);
  await expect(page.locator('[data-cal-note]')).toContainText('Nothing in November 2025.');
  await expect(cal.locator('button[data-day]')).toHaveCount(30);
  await cal.getByRole('button', { name: 'Previous month' }).click();
  await cal.getByRole('button', { name: 'Previous month' }).click();
  await expect(cal.getByRole('heading', { name: 'September 2025' })).toBeVisible();
  await expect(page).toHaveURL(/month=2025-09/);
});

test('calendar: Today goes to the current month and its day', async ({ page }) => {
  const now = new Date();
  const month = `${MONTH_NAMES[now.getUTCMonth()]} ${now.getUTCFullYear()}`;
  const today = now.toISOString().slice(0, 10);
  await openShell(page, '/views?kind=task&view=calendar&month=2024-02', { registry: registryWith(all) });
  const cal = page.locator('[data-calendar]');
  await expect(cal.getByRole('heading', { name: 'February 2024' })).toBeVisible();
  // a leap year
  await expect(cal.locator('button[data-day]')).toHaveCount(29);
  await cal.getByRole('button', { name: 'Today' }).click();
  await expect(cal.getByRole('heading', { name: month, exact: true })).toBeVisible();
  await expect(cal.locator(`[data-day="${today}"]`)).toHaveAttribute('aria-pressed', 'true');
  await expect(cal.locator(`[data-day="${today}"]`)).toHaveAccessibleName(/, today$/);
  await expect(page.locator('[data-day-list]')).toContainText('Nothing in this view is on this day.');
});

test('calendar: tapping a day lists its items below the grid, and an empty day says so', async ({ page }) => {
  await openShell(page, '/views?kind=task&view=calendar&month=2025-10', { registry: registryWith(all) });
  const cal = page.locator('[data-calendar]');
  const list = page.locator('[data-day-list]');
  await expect(list).toContainText('Tap a day to list its items.');
  await cal.locator('[data-day="2025-10-09"]').click();
  await expect(cal.locator('[data-day="2025-10-09"]')).toHaveAttribute('aria-pressed', 'true');
  await expect(list.getByRole('heading', { name: /9 October 2025/ })).toBeVisible();
  await expect(list.getByRole('link')).toHaveCount(1);
  await expect(list.getByRole('link', { name: /Change the synthetic generator oil/ })).toHaveAttribute('href', '/i/FT-1');
  await cal.locator('[data-day="2025-10-20"]').click();
  await expect(list.getByRole('link')).toHaveCount(0);
  await expect(list).toContainText('Nothing in this view is on this day.');
  await expect(cal.locator('[data-day="2025-10-09"]')).toHaveAttribute('aria-pressed', 'false');
  // moving to another month clears the pick
  await cal.getByRole('button', { name: 'Next month' }).click();
  await expect(list).toContainText('Tap a day to list its items.');
});

test('calendar: several items on a day, and the first titles in the cell', async ({ page }) => {
  await page.setViewportSize({ width: 1200, height: 900 });
  const items: MockItem[] = ['A', 'B', 'C', 'D'].map((n, k) => ({
    id: `FT-${k + 1}`,
    kind: 'task',
    title: `Synthetic pump ${n}`,
    status: 'open',
    tags: [],
    updated: T0 + k * 1000,
    v: 'v:1',
    seq: k + 3,
  }));
  await openShell(page, '/views?kind=task&view=calendar&month=2025-10', { items, head: 6, registry: registryWith(all) });
  const cell = page.locator('[data-calendar] [data-day="2025-10-09"]');
  await expect(cell).toHaveAttribute('data-count', '4');
  // the newest two titles (the view's sort), and a count of the rest
  await expect(cell).toContainText('Synthetic pump D');
  await expect(cell).toContainText('Synthetic pump C');
  await expect(cell).toContainText('+2 more');
  await expect(cell).not.toContainText('Synthetic pump A');
  await cell.click();
  await expect(page.locator('[data-day-list]').getByRole('link')).toHaveCount(4);
});

test('calendar: the arrow keys move between days and across months, and Tab reaches one day', async ({ page }) => {
  await openShell(page, '/views?kind=task&view=calendar&month=2025-10', { registry: registryWith(all) });
  const cal = page.locator('[data-calendar]');
  await cal.locator('[data-day="2025-10-30"]').focus();
  await page.keyboard.press('ArrowRight');
  await expect(cal.locator('[data-day="2025-10-31"]')).toBeFocused();
  await page.keyboard.press('ArrowRight');
  await expect(cal.getByRole('heading', { name: 'November 2025' })).toBeVisible();
  await expect(cal.locator('[data-day="2025-11-01"]')).toBeFocused();
  await page.keyboard.press('ArrowDown');
  await expect(cal.locator('[data-day="2025-11-08"]')).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(cal.locator('[data-day="2025-11-08"]')).toHaveAttribute('aria-pressed', 'true');
  // one stop in the grid
  await expect(cal.locator('button[data-day][tabindex="0"]')).toHaveCount(1);
});

test('calendar: the month in the address round trips, and a month that is not one is ignored', async ({ page }) => {
  const now = new Date();
  const month = `${MONTH_NAMES[now.getUTCMonth()]} ${now.getUTCFullYear()}`;
  await openShell(page, '/views?kind=task&view=calendar&month=2025-03', { registry: registryWith(all) });
  await expect(page.locator('[data-calendar]').getByRole('heading', { name: 'March 2025' })).toBeVisible();
  await expect(page.locator('[data-cal-note]')).toContainText('Nothing in March 2025.');
  await page.reload();
  await expect(page.locator('[data-calendar]').getByRole('heading', { name: 'March 2025' })).toBeVisible();
  // month is its own parameter: it is not read as a filter
  await expect(page.getByRole('combobox', { name: 'Status' })).toHaveValue('');
  await page.goto('/views?kind=task&view=calendar&month=2025-13');
  await expect(page.locator('[data-calendar]').getByRole('heading', { name: month })).toBeVisible();
  await page.goto('/views?kind=task&view=calendar&month=soon');
  await expect(page.locator('[data-calendar]').getByRole('heading', { name: month })).toBeVisible();
});

test('calendar: filters and words apply, and items with no date are counted, not placed', async ({ page }) => {
  const items: MockItem[] = [
    { id: 'FT-1', kind: 'task', title: 'Synthetic one', status: 'open', tags: [], updated: T0, v: 'v:1', seq: 3 },
    { id: 'FT-2', kind: 'task', title: 'Synthetic two', status: 'doing', tags: [], updated: T0 + DAY_MS, v: 'v:1', seq: 4 },
    { id: 'FT-3', kind: 'task', title: 'Synthetic undated', status: 'open', tags: [], updated: undefined as unknown as number, v: 'v:1', seq: 5 },
  ];
  await openShell(page, '/views?kind=task&view=calendar&month=2025-10', { items, head: 5, registry: registryWith(all) });
  const cal = page.locator('[data-calendar]');
  await expect(page.locator('[data-cal-note]')).toContainText('2 items in October 2025.');
  await expect(page.locator('[data-cal-note]')).toContainText('1 item with no date is not on the calendar.');
  await page.getByRole('combobox', { name: 'Status' }).selectOption('doing');
  await expect(cal.locator('[data-day="2025-10-09"]')).toHaveAttribute('data-count', '0');
  await expect(cal.locator('[data-day="2025-10-10"]')).toHaveAttribute('data-count', '1');
  await expect(page).toHaveURL(/status=doing/);
  await page.getByRole('searchbox', { name: 'Search these' }).fill('zzzz');
  await expect(page.getByText('Nothing matches')).toBeVisible();
  await expect(cal).toHaveCount(0);
});

test('calendar and timeline use the date column the view lists, and say so when there is none', async ({ page }) => {
  // a view that lists a date column the index has no value for yet (a due date): nothing is placed, nothing is made up
  const reg = registryWith([], ['title']);
  reg.columns.push({ name: 'due', label: 'Due', type: 'date', sort: true, filter: false });
  const view = (id: string, columns: string[]) => ({ id, label: id.charAt(0).toUpperCase() + id.slice(1), layout: id, columns, sort: null, filters: [] });
  reg.kinds[0]!.views.push(view('calendar', ['title', 'due']), view('timeline', ['title']));
  await openShell(page, '/views?kind=task&view=calendar&month=2025-10', { registry: reg });
  await expect(page.locator('[data-cal-note]')).toContainText('Days are by due.');
  await expect(page.locator('[data-cal-note]')).toContainText('2 items with no date are not on the calendar.');
  await expect(page.locator('[data-calendar] [data-count]:not([data-count="0"])')).toHaveCount(0);
  // a timeline that lists no date column has nothing to place items by
  await page.getByRole('group', { name: 'Layout' }).getByRole('button', { name: 'Timeline' }).click();
  await expect(page.getByText('This timeline has no date to use')).toBeVisible();
  await expect(page.locator('[data-row]')).toHaveCount(0);
});

test('with no items of the kind, the new layouts say why they are empty', async ({ page }) => {
  await openShell(page, '/views?kind=task&view=timeline', { items: [], registry: registryWith(all) });
  await expect(page.getByText('No tasks here')).toBeVisible();
  await expect(page.locator('[data-row]')).toHaveCount(0);
  await expect(page.locator('[data-calendar]')).toHaveCount(0);
  await expect(page.locator('[data-gallery-card]')).toHaveCount(0);
});

test('the new layouts keep every control 44 px, and nothing is hover-only', async ({ page }) => {
  await openShell(page, '/views?kind=task&view=calendar&month=2025-10', { registry: registryWith(all) });
  const small = async (sel: string) =>
    (
      await page
        .locator(sel)
        .evaluateAll((els) => els.map((e) => [e.getAttribute('aria-label') ?? e.textContent ?? '', e.getBoundingClientRect().height, e.getBoundingClientRect().width] as const))
    ).filter(([, h, w]) => h < 43.5 || w < 43.5);
  await expect(page.locator('[data-calendar]')).toBeVisible();
  expect(await small('[data-calendar] button, main .seg-btn, main select, main input[type="search"]')).toEqual([]);
  await page.locator('[data-calendar] [data-day="2025-10-10"]').click();
  expect(await small('[data-day-list] a')).toEqual([]);
  await page.getByRole('group', { name: 'Layout' }).getByRole('button', { name: 'Timeline' }).click();
  await expect(page.locator('[data-entry]').first()).toBeVisible();
  expect(await small('[data-entry]')).toEqual([]);
  await page.getByRole('group', { name: 'Layout' }).getByRole('button', { name: 'Gallery' }).click();
  await expect(page.locator('[data-gallery-card]').first()).toBeVisible();
  expect(await small('[data-gallery-card]')).toEqual([]);
});
