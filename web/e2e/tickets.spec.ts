import type { Page } from '@playwright/test';
import { expect, openShell, test } from './fixtures';
import type { MockItem } from './mockapi';

// The Tickets list at /views?kind=task (Portal stage 2B, FT-542; redesigned
// in FT-655, split view FT-656). Search, lane pills, filter chips (open by
// default), Hide FlynnOS (a switch kept on this device), a pinned Needs you
// group, epic groups, quick create through the command route, and on a wide
// window the open ticket beside the list. Runs at both sizes (desktop 1440 and
// phone 390). On a phone (FT-659) the filters sit in a sheet behind one
// "Filters" chip and New is a floating button. Every row is synthetic.

const T0 = 1_760_000_000_000;

const row = (n: number, kind: string, title: string, over: Partial<MockItem> = {}): MockItem => ({
  id: `FT-${n}`,
  kind,
  title,
  status: 'open',
  tags: [],
  updated: T0 + n * 1000,
  v: 'v:1',
  seq: n,
  ...over,
});

const items = (): MockItem[] => [
  row(10, 'epic', 'Synthetic garden project'),
  row(20, 'epic', 'Synthetic portal stage'),
  row(11, 'task', 'Water the synthetic tomatoes', { priority: 'high', category: 'home', parent: 'FT-10' }),
  row(12, 'task', 'Fix the synthetic gate latch', { status: 'doing', priority: 'low', category: 'home' }),
  row(13, 'task', 'Build the synthetic list screen', { priority: 'normal', category: 'flynnos', parent: 'FT-20' }),
  row(14, 'task', 'Old synthetic chore', { status: 'done', category: 'home' }),
];

const open = (page: Page) => openShell(page, '/views?kind=task', { items: items(), head: 30 });
const shown = (page: Page) => page.locator('[data-ticket]').evaluateAll((els) => els.map((e) => e.getAttribute('data-ticket')));
const groups = (page: Page) => page.locator('[data-group]').evaluateAll((els) => els.map((e) => e.getAttribute('data-group')));
/** The list and the open ticket side by side (FT-656): 1100 px and wider. */
const wide = (page: Page) => (page.viewportSize()?.width ?? 0) >= 1100;
type FilterName = 'Status' | 'Priority' | 'Kind' | 'Area';
const sheetOf = (page: Page) => page.getByRole('dialog', { name: 'Filters' });

/** Set one of the four filters: its chip's list on a wide window, the Filters sheet on a phone (FT-659). */
async function filterBy(page: Page, name: FilterName, value: string, label = value) {
  if (wide(page)) {
    await page.getByRole('combobox', { name }).selectOption(value);
    return;
  }
  await page.locator('[data-filters-open]').click();
  const sheet = sheetOf(page);
  await sheet.getByRole('group', { name }).getByRole('button', { name: label, exact: true }).click();
  await sheet.getByRole('button', { name: /^Show \d+ tickets?$/ }).click();
  await expect(sheet).toBeHidden();
}

test('the Tickets list shows open tickets grouped under their epic, No epic last', async ({ page }) => {
  await open(page);
  await expect(page.getByRole('main').getByRole('heading', { name: 'Tickets', exact: true })).toBeVisible();
  await expect.poll(() => groups(page)).toEqual(['FT-10', 'FT-20', 'none']);
  await expect.poll(() => shown(page)).toEqual(['FT-11', 'FT-13', 'FT-12']);
  await expect(page.getByRole('button', { name: 'Synthetic garden project (FT-10), 1 ticket' })).toHaveAttribute('aria-expanded', 'true');
  await expect(page.locator('[data-group="none"]')).toContainText('No epic');
  await expect(page.locator('[data-ticket="FT-11"]')).toHaveAttribute('href', '/i/FT-11');
  // a row: the id, the title, the status pill coloured by its group, the kind's icon (named) and area, the priority
  const r = page.locator('[data-ticket="FT-12"]');
  await expect(r).toContainText('FT-12');
  await expect(r).toContainText('Fix the synthetic gate latch');
  await expect(r.locator('[data-status-group]')).toHaveText('doing');
  await expect(r.locator('[data-status-group]')).toHaveAttribute('data-status-group', 'active');
  await expect(r.getByRole('img', { name: 'Task' })).toBeVisible();
  await expect(r.locator('.km')).toHaveText('home');
  await expect(page.locator('[data-ticket="FT-11"]')).toContainText('high');
  // the done ticket is not open: left out until the status filter says All
  await expect(page.locator('[data-ticket="FT-14"]')).toHaveCount(0);
  await expect(page.locator('[data-views-footer]')).toContainText('5 of 6 shown');
  await expect(page.locator('[data-views-footer]')).toContainText(/Synced \d\d:\d\d/);
  // the two epics count too: they are on screen, as headings
  await expect(page.locator('[data-tickets-count]')).toHaveText('5');
  // the layouts, smart filters and saved views are behind More
  await expect(page.getByRole('radiogroup', { name: 'Layout' })).toHaveCount(0);
});

test('a group folds shut and opens again', async ({ page }) => {
  await open(page);
  const head = page.getByRole('button', { name: 'Synthetic garden project (FT-10), 1 ticket' });
  // a drawn chevron, not a font glyph: it turns to point right when the group is shut
  const chev = head.locator('svg.chev');
  await expect(chev).toBeVisible();
  await expect(chev).not.toHaveClass(/shut/);
  await head.click();
  await expect(head).toHaveAttribute('aria-expanded', 'false');
  await expect(chev).toHaveClass(/shut/);
  await expect.poll(() => shown(page)).toEqual(['FT-13', 'FT-12']);
  await head.click();
  await expect(chev).not.toHaveClass(/shut/);
  await expect.poll(() => shown(page)).toEqual(['FT-11', 'FT-13', 'FT-12']);
});

test('the search box narrows by words, "/" focuses it, and the address keeps the words', async ({ page }) => {
  await open(page);
  const search = page.getByRole('searchbox', { name: 'Search tickets' });
  await expect.poll(() => shown(page)).toHaveLength(3);
  await page.keyboard.press('/');
  await expect(search).toBeFocused();
  await search.fill('latch');
  await expect.poll(() => shown(page)).toEqual(['FT-12']);
  await expect.poll(() => groups(page)).toEqual(['none']);
  await expect(page).toHaveURL(/q=latch/);
  await search.fill('zzzz');
  await expect(page.getByText('Nothing matches')).toBeVisible();
  await page.getByRole('button', { name: 'Clear the filters' }).click();
  await expect.poll(() => shown(page)).toEqual(['FT-11', 'FT-13', 'FT-12']);
});

test('status, priority and area chips filter the list', async ({ page }) => {
  await open(page);
  if (wide(page)) await expect(page.getByRole('combobox', { name: 'Status' })).toHaveValue('');
  else await expect(page.locator('[data-filters-open]')).toHaveText('Filters');
  await filterBy(page, 'Status', 'all', 'All');
  await expect.poll(() => shown(page)).toEqual(['FT-11', 'FT-13', 'FT-14', 'FT-12']);
  await filterBy(page, 'Status', 'active', 'Active');
  await expect.poll(() => shown(page)).toEqual(['FT-12']);
  await expect(page).toHaveURL(/status=active/);
  await filterBy(page, 'Status', '', 'Open');
  await filterBy(page, 'Priority', 'high');
  await expect.poll(() => shown(page)).toEqual(['FT-11']);
  await filterBy(page, 'Priority', '', 'All');
  await filterBy(page, 'Area', 'flynnos');
  await expect.poll(() => shown(page)).toEqual(['FT-13']);
  // a reload comes back to the same filter
  await page.reload();
  if (wide(page)) await expect(page.getByRole('combobox', { name: 'Area' })).toHaveValue('flynnos');
  else await expect(page.locator('[data-filters-open]')).toHaveText(/Filters\s*· 1/);
  await expect.poll(() => shown(page)).toEqual(['FT-13']);
});

test('Area shows the category labels the server sends, never a code it has a label for', async ({ page }) => {
  await openShell(page, '/views?kind=task', {
    items: [
      row(31, 'task', 'Synthetic labelled ticket', { status: 'todo', category: 'home.garden', category_label: 'Garden' }),
      row(32, 'task', 'Synthetic unlabelled ticket', { status: 'todo', category: 'shed' }),
    ],
    head: 40,
  });
  await expect.poll(() => shown(page)).toHaveLength(2);
  await expect(page.locator('[data-ticket="FT-31"] .km')).toHaveText('Garden');
  await expect(page.locator('[data-ticket="FT-32"] .km')).toHaveText('shed');
  if (wide(page)) {
    await expect(page.getByRole('combobox', { name: 'Area' }).locator('option')).toHaveText(['All', 'Garden', 'shed']);
  } else {
    await page.locator('[data-filters-open]').click();
    await expect(sheetOf(page).getByRole('group', { name: 'Area' }).getByRole('button')).toHaveText(['All', 'Garden', 'shed']);
    await page.keyboard.press('Escape');
    await expect(sheetOf(page)).toBeHidden();
  }
  await filterBy(page, 'Area', 'home.garden', 'Garden');
  await expect.poll(() => shown(page)).toEqual(['FT-31']);
});

test('Hide FlynnOS is a switch: off at first, hides the FlynnOS tickets, and is remembered', async ({ page }) => {
  await open(page);
  const hide = page.getByRole('switch', { name: 'Hide FlynnOS' });
  await expect(hide).not.toBeChecked();
  await expect.poll(() => shown(page)).toContain('FT-13');
  await hide.check();
  await expect.poll(() => shown(page)).toEqual(['FT-11', 'FT-12']);
  // its epic is in no FlynnOS area itself, so it stays and says why it is empty (FT-689)
  await expect.poll(() => groups(page)).toEqual(['FT-10', 'FT-20', 'none']);
  await expect(page.locator('[data-group-empty="FT-20"]')).toHaveText('Its 1 ticket does not match the filters');
  await expect(page.locator('[data-views-footer]')).toContainText('4 of 6 shown · FlynnOS hidden');
  await page.reload();
  await expect(page.getByRole('switch', { name: 'Hide FlynnOS' })).toBeChecked();
  await expect.poll(() => shown(page)).toEqual(['FT-11', 'FT-12']);
  await page.getByRole('switch', { name: 'Hide FlynnOS' }).uncheck();
  await expect.poll(() => shown(page)).toEqual(['FT-11', 'FT-13', 'FT-12']);
});

// ---- lanes and the pinned Needs you group ----

const laned = (): MockItem[] => [
  row(40, 'epic', 'Synthetic shed epic', { status: 'active' }),
  row(41, 'task', 'Synthetic waiting job', { status: 'waiting', parent: 'FT-40' }),
  row(42, 'task', 'Synthetic doing job', { status: 'doing', parent: 'FT-40' }),
  row(43, 'task', 'Synthetic ready job', { status: 'todo' }),
  row(44, 'idea', 'Synthetic shed idea', { status: 'new' }),
  row(45, 'bug', 'Synthetic fixing job', { status: 'fixing' }),
];

test('the lane pills count from the data and narrow the same list', async ({ page }) => {
  await openShell(page, '/views?kind=task', { items: laned(), head: 50 });
  const lanes = page.getByRole('group', { name: 'Lanes' });
  await expect(lanes.locator('[data-lane="all"]')).toHaveText(/All\s*6/);
  await expect(lanes.locator('[data-lane="waiting"]')).toHaveText(/^Blocked or waiting\s*1$/);
  await expect(lanes.locator('[data-lane="progress"]')).toHaveText(/In progress\s*3/);
  await expect(lanes.locator('[data-lane="ready"]')).toHaveText(/Ready\s*1/);
  await expect(lanes.locator('[data-lane="ideas"]')).toHaveText(/Backlog\s*1/);
  await lanes.locator('[data-lane="progress"]').click();
  await expect(lanes.locator('[data-lane="progress"]')).toHaveAttribute('aria-pressed', 'true');
  await expect.poll(() => shown(page)).toEqual(['FT-42', 'FT-45']);
  await expect(page).toHaveURL(/lane=progress/);
  // the same pill again is All
  await lanes.locator('[data-lane="progress"]').click();
  await expect.poll(() => shown(page)).toHaveLength(5);
  await lanes.locator('[data-lane="ideas"]').click();
  await expect.poll(() => shown(page)).toEqual(['FT-44']);
  await lanes.locator('[data-lane="all"]').click();
  await expect.poll(() => shown(page)).toHaveLength(5);
});

test('the lane pills all fit beside the open ticket on a wide window: they wrap, none is cut off', async ({ page }) => {
  await open(page);
  if (!wide(page)) return;
  await page.locator('[data-ticket="FT-11"]').click();
  await expect(page.locator('[data-ticket-pane]')).toBeVisible();
  const box = await page.locator('[data-lanes]').evaluate((e) => {
    const r = e.getBoundingClientRect();
    return { right: r.right, sw: e.scrollWidth, cw: e.clientWidth };
  });
  const rights = await page.locator('[data-lanes] button').evaluateAll((els) => els.map((e) => e.getBoundingClientRect().right));
  expect(rights.length).toBe(6);
  for (const r of rights) expect(r).toBeLessThanOrEqual(box.right + 0.5);
  expect(box.sw).toBeLessThanOrEqual(box.cw + 1);
  await expect(page.locator('[data-lanes] [data-lane="ideas"]')).toBeInViewport({ ratio: 1 });
});

test('tickets that need Flynn are pinned on top in amber and not repeated in their epic', async ({ page }) => {
  await openShell(page, '/views?kind=task', {
    items: [
      ...laned(),
      row(46, 'question', 'Synthetic question for the owner', { status: 'asked', lane: 'needs_flynn', parent: 'FT-40' }),
      row(47, 'task', 'Synthetic job waiting on the owner', { status: 'waiting', lane: 'needs_flynn', needs_you: true }),
    ],
    head: 50,
  });
  await expect.poll(() => shown(page)).toHaveLength(7);
  const needs = page.getByRole('group', { name: 'Lanes' }).locator('[data-lane="needs"]');
  await expect(needs).toHaveText(/Needs you\s*2/);
  await expect.poll(() => groups(page)).toEqual(['needs', 'FT-40', 'none']);
  const pinned = page.getByRole('region', { name: /^Needs you, 2 tickets/ });
  await expect(pinned.locator('[data-ticket]')).toHaveCount(2);
  // FT-46 belongs to FT-40 but shows only once, in Needs you
  await expect(page.locator('[data-ticket="FT-46"]')).toHaveCount(1);
  await expect(page.getByRole('button', { name: 'Synthetic shed epic (FT-40), 2 tickets' })).toBeVisible();
  await needs.click();
  await expect.poll(() => shown(page)).toEqual(['FT-47', 'FT-46']);
});

test('New ticket makes a ticket through the command route and opens it', async ({ page }) => {
  const state = await open(page);
  await page.getByRole('button', { name: 'New ticket' }).click();
  // a wide window: the form fills the right pane (FT-670); a phone: the sheet
  const box = wide(page) ? page.locator('[data-ticket-pane]') : page.getByRole('dialog', { name: 'New ticket' });
  await expect(box.locator('[data-new-ticket]')).toBeVisible();
  const create = box.getByRole('button', { name: 'Create' });
  // the subject is required
  await expect(create).toBeDisabled();
  await expect(box.getByRole('radio', { name: 'Task' })).toBeChecked();
  await box.getByRole('textbox', { name: /^Subject/ }).fill('Buy synthetic seed packets');
  await box.getByRole('combobox', { name: /^Priority/ }).selectOption('normal');
  await box.getByRole('combobox', { name: /^Category/ }).selectOption('home');
  await create.click();
  await expect(page).toHaveURL(/\/i\/FT-21$/);
  const plan = state.commands.find((c) => c.mode === 'plan');
  expect(plan?.ops).toEqual([{ op: 'create', kind: 'task', fields: { subject: 'Buy synthetic seed packets', category: 'home', priority: 'normal' } }]);
  expect(state.commands.some((c) => c.mode === 'apply' && typeof c.plan_id === 'string')).toBe(true);
});

// ---- layouts inside the Tickets screen (FT-668) ----

const layoutItems = (): MockItem[] => [
  row(10, 'epic', 'Synthetic garden project', { status: 'todo' }),
  row(31, 'task', 'Alpha synthetic task', { status: 'todo', priority: 'high', category: 'home', parent: 'FT-10', due: '2026-01-05' }),
  row(32, 'bug', 'Beta synthetic bug', { status: 'fixing', priority: 'urgent', category: 'flynnos', due: '2026-01-20' }),
  row(33, 'idea', 'Gamma synthetic idea', { status: 'new', priority: 'low', category: 'home' }),
  row(34, 'task', 'Delta synthetic task', { status: 'done', category: 'home' }),
];

const SMART_ALL = [
  { id: 'blocked-on-me', label: 'Blocked on me' },
  { id: 'due-this-week', label: 'Due this week' },
  { id: 'recent-decisions', label: 'Recent decisions' },
  { id: 'shop-and-fleet', label: 'Shop & fleet' },
];

const openLayouts = (page: Page, path = '/views?kind=task') =>
  openShell(page, path, { items: layoutItems(), head: 40, smart: { filters: SMART_ALL, runs: {}, truncated: {} } });

/** Open the More menu: a pop-over on a wide window, folded in the Filters sheet on a phone. */
async function openMore(page: Page) {
  if (wide(page)) {
    await page.locator('[data-tickets-more-open]').click();
    return page.locator('[data-tickets-more]');
  }
  await page.locator('[data-filters-open]').click();
  const sheet = sheetOf(page);
  await sheet.getByText('More: layout, smart filters, saved views').click();
  return sheet;
}

async function pickLayout(page: Page, label: string) {
  const menu = await openMore(page);
  await menu.getByRole('radiogroup', { name: 'Layout' }).getByRole('radio', { name: label }).click();
  // picking a layout closes the menu (and the phone's sheet)
  await expect(page.getByRole('radiogroup', { name: 'Layout' })).toBeHidden();
}

test('More is a compact menu: the layouts as a radio group with the current one ticked, and only ticket smart filters', async ({ page }) => {
  await openLayouts(page);
  const menu = await openMore(page);
  const radios = menu.getByRole('radiogroup', { name: 'Layout' }).getByRole('radio');
  await expect(radios).toHaveText(['✓List', 'Table', 'Timeline', 'Board']);
  await expect(menu.getByRole('radio', { name: 'List' })).toHaveAttribute('aria-checked', 'true');
  // Recent decisions and Shop & fleet are not ticket views: not offered here
  await expect(menu.locator('[data-smart] button')).toHaveText(['Blocked on me', 'Due this week']);
  await expect(menu.getByRole('button', { name: 'Save this view' })).toBeVisible();
  if (wide(page)) {
    // Escape closes the menu and gives focus back to More
    await page.keyboard.press('Escape');
    await expect(page.locator('[data-tickets-more]')).toHaveCount(0);
    await expect(page.locator('[data-tickets-more-open]')).toBeFocused();
  }
});

test('the layout stays on the Tickets screen, is kept in the address and remembered on this device', async ({ page }) => {
  await openLayouts(page);
  await pickLayout(page, 'Table');
  // still the Tickets screen: its header, lanes and switch; not the old Views screen
  await expect(page.getByRole('main').getByRole('heading', { name: 'Tickets', exact: true })).toBeVisible();
  await expect(page.locator('[data-lanes]')).toBeVisible();
  await expect(page.getByRole('switch', { name: 'Hide FlynnOS' })).toBeVisible();
  await expect(page.locator('[data-back-to-tickets]')).toHaveCount(0);
  await expect(page.getByRole('table', { name: 'Tickets, table' })).toBeVisible();
  await expect(page).toHaveURL(/kind=task&layout=table/);
  await page.reload();
  await expect(page.getByRole('table', { name: 'Tickets, table' })).toBeVisible();
  // the address without a layout opens the one kept on this device
  await page.goto('/views?kind=task');
  await expect(page.getByRole('table', { name: 'Tickets, table' })).toBeVisible();
  await expect(page).toHaveURL(/layout=table/);
  const menu = await openMore(page);
  await expect(menu.getByRole('radio', { name: 'Table' })).toHaveAttribute('aria-checked', 'true');
  await menu.getByRole('radio', { name: 'List' }).click();
  await expect.poll(() => groups(page)).toEqual(['FT-10', 'none']);
  await expect(page).toHaveURL(/\/views\?kind=task$/);
});

test('Table: sortable columns with a kind icon, the sort in the address', async ({ page }) => {
  await openLayouts(page, '/views?kind=task&layout=table');
  const table = page.getByRole('table', { name: 'Tickets, table' });
  await expect(table.getByRole('columnheader')).toHaveText(['ID', 'Kind', 'Title', 'Made by', 'Status', 'Priority', 'Area', 'Epic', 'Due', 'Updated▼']);
  // newest change first to start with; the done ticket is left out (Status is Open)
  await expect.poll(() => shown(page)).toEqual(['FT-33', 'FT-32', 'FT-31', 'FT-10']);
  await expect(table.getByRole('columnheader', { name: /Updated/ })).toHaveAttribute('aria-sort', 'descending');
  const r = table.getByRole('row').filter({ has: page.locator('[data-ticket="FT-32"]') });
  await expect(r.getByRole('img', { name: 'Bug' })).toBeVisible();
  await expect(r).toContainText('fixing');
  await expect(r).toContainText('urgent');
  await expect(table.getByRole('row').filter({ has: page.locator('[data-ticket="FT-31"]') })).toContainText('Synthetic garden project');
  await table.getByRole('button', { name: /^ID/ }).click();
  await expect(table.getByRole('columnheader', { name: /^ID/ })).toHaveAttribute('aria-sort', 'ascending');
  await expect.poll(() => shown(page)).toEqual(['FT-10', 'FT-31', 'FT-32', 'FT-33']);
  await table.getByRole('button', { name: /^ID/ }).click();
  await expect(table.getByRole('columnheader', { name: /^ID/ })).toHaveAttribute('aria-sort', 'descending');
  await expect.poll(() => shown(page)).toEqual(['FT-33', 'FT-32', 'FT-31', 'FT-10']);
  await table.getByRole('button', { name: /^Priority/ }).click();
  await expect.poll(() => shown(page)).toEqual(['FT-32', 'FT-31', 'FT-33', 'FT-10']);
  await expect(page).toHaveURL(/sort=priority&dir=asc/);
  await page.reload();
  await expect.poll(() => shown(page)).toEqual(['FT-32', 'FT-31', 'FT-33', 'FT-10']);
  // only the table scrolls sideways, never the page
  const sideways = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  expect(sideways).toBeLessThanOrEqual(1);
  if (wide(page)) {
    // a row opens its ticket in the right pane; the table stays
    await table.locator('[data-ticket="FT-31"]').click();
    await expect(page).toHaveURL(/\/i\/FT-31$/);
    await expect(page.locator('[data-ticket-pane]')).toBeVisible();
    await expect(page.getByRole('table', { name: 'Tickets, table' })).toBeVisible();
  }
});

test('Timeline: dated tickets on weeks with a Today line, the rest under No date', async ({ page }) => {
  await openLayouts(page, '/views?kind=task&layout=timeline');
  const tl = page.locator('[data-ticket-timeline]');
  await expect(tl).toBeVisible();
  await expect(tl.locator('[data-week="2026-01-05"] [data-ticket]')).toHaveText(/FT-31/);
  await expect(tl.locator('[data-week="2026-01-19"] [data-ticket]')).toHaveText(/FT-32/);
  await expect(tl.locator('[data-today]')).toHaveCount(1);
  await expect(tl.locator('[data-timeline-nodate] [data-ticket]')).toHaveCount(2);
  await expect(tl.locator('[data-timeline-nodate]')).toContainText('No date');
  await expect(tl.locator('[data-timeline-nodate]')).toContainText('FT-33');
  await expect(tl.locator('[data-timeline-note]')).toHaveText('2 of 4 with a date');
  // by last change every ticket has a day, so No date goes
  await tl.getByRole('radio', { name: 'Last change' }).click();
  await expect(tl.locator('[data-timeline-nodate]')).toHaveCount(0);
  await expect(page).toHaveURL(/layout=timeline&by=updated/);
  // nothing dated: a clear empty state, the tickets still listed under No date
  await filterBy(page, 'Kind', 'idea', 'Idea');
  await tl.getByRole('radio', { name: 'Due date' }).click();
  await expect(tl.locator('[data-timeline-empty]')).toContainText('No dates to place');
  await expect.poll(() => shown(page)).toEqual(['FT-33']);
});

test('a row shows its due date, amber only when it is past or within three days', async ({ page }) => {
  const soon = new Date(Date.now() + 86_400_000).toISOString().slice(0, 10);
  await openShell(page, '/views?kind=task', {
    items: [
      row(51, 'task', 'Synthetic task due soon', { status: 'todo', due: soon }),
      row(52, 'task', 'Synthetic task due later', { status: 'todo', due: '2099-06-15' }),
      row(53, 'task', 'Synthetic task overdue', { status: 'todo', due: '2026-01-05' }),
      row(54, 'task', 'Synthetic task with no date', { status: 'todo' }),
    ],
    head: 60,
  });
  await expect.poll(() => shown(page)).toHaveLength(4);
  const due = (id: string) => page.locator(`[data-ticket="${id}"] .due`);
  await expect(due('FT-52')).toHaveText('due Jun 15');
  await expect(due('FT-52')).not.toHaveClass(/soon/);
  await expect(due('FT-51')).toHaveClass(/soon/);
  await expect(due('FT-53')).toHaveText('due Jan 5');
  await expect(due('FT-53')).toHaveClass(/soon/);
  await expect(due('FT-54')).toHaveCount(0);
  // the Table's Due column shows the same days
  await pickLayout(page, 'Table');
  const table = page.getByRole('table', { name: 'Tickets, table' });
  await expect(table.locator('td.c-due[data-due="2099-06-15"]')).toHaveText('Jun 15');
  await expect(table.locator('td.c-due[data-due="2026-01-05"]')).toHaveClass(/soon/);
});

test('Timeline places a ticket by its planned or start date when it has no due date', async ({ page }) => {
  await openShell(page, '/views?kind=task&layout=timeline', {
    items: [
      row(61, 'task', 'Synthetic planned task', { status: 'todo', planned: '2026-02-04' }),
      row(62, 'task', 'Synthetic started task', { status: 'todo', start: '2026-02-11' }),
      row(63, 'task', 'Synthetic undated task', { status: 'todo' }),
    ],
    head: 70,
  });
  const tl = page.locator('[data-ticket-timeline]');
  await expect(tl.locator('[data-week="2026-02-02"] [data-ticket]')).toHaveText(/FT-61/);
  await expect(tl.locator('[data-week="2026-02-09"] [data-ticket]')).toHaveText(/FT-62/);
  await expect(tl.locator('[data-timeline-nodate] [data-ticket]')).toHaveText(/FT-63/);
  await expect(tl.locator('[data-timeline-note]')).toHaveText('2 of 3 with a date');
});

test('Board: one column per status group, Done only when the Status filter has it, a move changes the status', async ({ page }) => {
  const state = await openLayouts(page, '/views?kind=task&layout=board');
  const board = page.getByRole('group', { name: 'Tickets, board' });
  const col = (k: string) => board.locator(`[data-board-col="${k}"]`);
  await expect(board.locator('[data-board-col]')).toHaveCount(4);
  await expect(board.locator('h3')).toHaveText([/^Backlog\s*1$/, /^To do\s*2$/, /^Active\s*1$/, /^Waiting\s*0$/]);
  await expect(col('backlog').locator('[data-card="FT-33"]')).toBeVisible();
  await expect(col('todo').locator('[data-card="FT-31"]')).toBeVisible();
  await expect(col('active').locator('[data-card="FT-32"]')).toBeVisible();
  // an epic is a card like any other ticket (FT-689)
  await expect(col('todo').locator('[data-card="FT-10"]').getByRole('img', { name: 'Epic' })).toBeVisible();
  // a card: id, the kind's icon, the title and a priority dot
  const card = col('active').locator('[data-card="FT-32"]');
  await expect(card).toContainText('FT-32');
  await expect(card).toContainText('Beta synthetic bug');
  await expect(card.getByRole('img', { name: 'Bug' })).toBeVisible();
  await expect(card.locator('.dot.p-urgent')).toHaveCount(1);
  // no fixed-height scroll boxes: a column is as tall as its cards
  const scrolls = await board.locator('[data-board-col]').evaluateAll((els) => els.map((e) => getComputedStyle(e).overflowY));
  expect(scrolls.every((o) => o === 'visible')).toBe(true);
  // the page is not widened (a phone would zoom out to fit a too-wide board)
  expect(await page.evaluate(() => window.innerWidth)).toBe(page.viewportSize()!.width);
  const sideways = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  expect(sideways).toBeLessThanOrEqual(1);

  // moving a card plans, then applies, the kind's own status in that group
  await page.getByRole('combobox', { name: 'Move FT-31 to' }).selectOption('active');
  await expect(col('active').locator('[data-card="FT-31"]')).toBeVisible();
  expect(state.commands.map((c) => c.mode)).toEqual(['plan', 'apply']);
  expect(state.commands[0]!.ops).toEqual([{ op: 'update', id: 'FT-31', set: { status: 'doing' }, expected_version: 'v:1' }]);

  await filterBy(page, 'Status', 'all', 'All');
  await expect(board.locator('[data-board-col]')).toHaveCount(5);
  await expect(col('done').locator('[data-card="FT-34"]')).toBeVisible();
});

for (const [layout, structure] of [
  ['list', '[data-group]'],
  ['table', 'table'],
  ['timeline', '[data-ticket-timeline]'],
  ['board', '[data-ticket-board]'],
] as const) {
  test(`the ${layout} layout obeys Hide FlynnOS and the Kind filter`, async ({ page }) => {
    await openLayouts(page, `/views?kind=task&layout=${layout}`);
    await expect(page.locator(`[data-ticket-rows] ${structure}`).first()).toBeVisible();
    // the epic is a row or a card, but in the List it is the heading
    const epic = layout === 'list' ? [] : ['FT-10'];
    await expect.poll(async () => (await shown(page)).sort()).toEqual([...epic, 'FT-31', 'FT-32', 'FT-33']);
    await page.getByRole('switch', { name: 'Hide FlynnOS' }).check();
    await expect.poll(async () => (await shown(page)).sort()).toEqual([...epic, 'FT-31', 'FT-33']);
    await page.getByRole('switch', { name: 'Hide FlynnOS' }).uncheck();
    await filterBy(page, 'Kind', 'bug', 'Bug');
    await expect.poll(() => shown(page)).toEqual(['FT-32']);
    await expect(page).toHaveURL(layout === 'list' ? /\/views\?kind=task&type=bug$/ : new RegExp(`type=bug&layout=${layout}`));
  });
}

test('Codex keeps the Views screen: no ticket controls there', async ({ page }) => {
  await openShell(page, '/views?kind=article', { items: [...items(), row(30, 'article', 'Synthetic notes article', { seq: 31 })], head: 40 });
  await expect(page.getByRole('main').getByRole('heading', { name: 'Views', exact: true })).toBeVisible();
  await expect(page.getByRole('list', { name: 'Codex articles, list' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'New ticket' })).toHaveCount(0);
  await expect(page.getByRole('switch', { name: 'Hide FlynnOS' })).toHaveCount(0);
  await expect(page.locator('[data-ticket-pane]')).toHaveCount(0);
});

test('on a phone every ticket control is a 44 px target; no size scrolls sideways', async ({ page }) => {
  await open(page);
  await expect.poll(() => shown(page)).toEqual(['FT-11', 'FT-13', 'FT-12']);
  const sizes = await page
    .locator(
      'main [data-tickets-controls] .chip, main [data-tickets-controls] .tog, main [data-lanes] button, main .search, main [data-new-ticket-open], main [data-group], main .fold, main [data-epic], main [data-ticket]',
    )
    .evaluateAll((els) => els.map((e) => [e.getAttribute('aria-label') ?? e.textContent ?? '', e.getBoundingClientRect().height] as const));
  expect(sizes.length).toBeGreaterThan(12);
  // the desktop list is compact (the mockup's sizes); below the split width everything is a finger target
  const min = wide(page) ? 27.5 : 43.5;
  for (const [name, h] of sizes) expect(h, name).toBeGreaterThanOrEqual(min);
  const sideways = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  expect(sideways).toBeLessThanOrEqual(1);
});

// ---- the phone: the filters sheet and the floating New button (FT-659) ----

/** On a wide window none of the phone layout shows: the four chips and the header's New stay (true: the test is done). */
async function desktopUnchanged(page: Page): Promise<boolean> {
  if (!wide(page)) return false;
  for (const name of ['Status', 'Priority', 'Kind', 'Area']) await expect(page.getByRole('combobox', { name })).toBeVisible();
  await expect(page.locator('.lhead [data-new-ticket-open]')).toBeVisible();
  await expect(page.locator('[data-filters-open]')).toHaveCount(0);
  await expect(page.locator('.fab')).toHaveCount(0);
  await expect(sheetOf(page)).toHaveCount(0);
  return true;
}

test('on a phone the filters sit in a sheet: it opens, keeps focus inside, and Escape, the backdrop or Close shut it', async ({ page }) => {
  await open(page);
  if (await desktopUnchanged(page)) return;
  await expect.poll(() => shown(page)).toHaveLength(3);
  // one Filters chip and the switch, no chip lists
  await expect(page.getByRole('combobox', { name: 'Status' })).toHaveCount(0);
  await expect(page.locator('[data-tickets-controls]').getByRole('switch', { name: 'Hide FlynnOS' })).toBeVisible();
  const chip = page.locator('[data-filters-open]');
  const sheet = sheetOf(page);
  await chip.click();
  await expect(sheet).toBeVisible();
  for (const g of ['Status', 'Priority', 'Kind', 'Area']) await expect(sheet.getByRole('group', { name: g })).toBeVisible();
  await expect(sheet.getByRole('switch', { name: 'Hide FlynnOS' })).toBeVisible();
  await expect(sheet.getByRole('button', { name: 'Show 5 tickets' })).toBeVisible();
  // a modal: focus is inside it, and stays there through Tab
  const inside = () => page.evaluate(() => document.activeElement?.closest('dialog')?.getAttribute('aria-label') ?? null);
  await expect.poll(inside).toBe('Filters');
  for (let n = 0; n < 6; n += 1) await page.keyboard.press('Tab');
  await expect.poll(inside).toBe('Filters');
  // every target in the sheet is at least 44 px tall
  const sizes = await sheet
    .locator('header button, [data-filter-group] button, .tog, summary, .ffoot button')
    .evaluateAll((els) => els.map((e) => [e.textContent ?? '', e.getBoundingClientRect().height] as const));
  expect(sizes.length).toBeGreaterThan(12);
  for (const [name, h] of sizes) expect(h, name).toBeGreaterThanOrEqual(43.5);
  await page.keyboard.press('Escape');
  await expect(sheet).toBeHidden();
  // the backdrop (above the sheet) closes it too
  await chip.click();
  await expect(sheet).toBeVisible();
  await page.mouse.click(195, 20);
  await expect(sheet).toBeHidden();
  await chip.click();
  await sheet.getByRole('button', { name: 'Close' }).click();
  await expect(sheet).toBeHidden();
});

test('on a phone a filter picked in the sheet applies, counts on the chip, and Clear undoes it', async ({ page }) => {
  await open(page);
  if (await desktopUnchanged(page)) return;
  await expect.poll(() => shown(page)).toHaveLength(3);
  await page.locator('[data-filters-open]').click();
  const sheet = sheetOf(page);
  const high = sheet.getByRole('group', { name: 'Priority' }).getByRole('button', { name: 'high', exact: true });
  await high.click();
  await expect(high).toHaveAttribute('aria-pressed', 'true');
  // the real count of what the list now shows
  await expect(sheet.getByRole('button', { name: 'Show 1 ticket', exact: true })).toBeVisible();
  await sheet.getByRole('switch', { name: 'Hide FlynnOS' }).check();
  await sheet.getByRole('button', { name: 'Clear' }).click();
  await expect(high).toHaveAttribute('aria-pressed', 'false');
  await expect(sheet.getByRole('switch', { name: 'Hide FlynnOS' })).not.toBeChecked();
  await expect(sheet.getByRole('button', { name: 'Show 5 tickets' })).toBeVisible();
  await high.click();
  await sheet.getByRole('button', { name: 'Show 1 ticket', exact: true }).click();
  await expect(sheet).toBeHidden();
  await expect.poll(() => shown(page)).toEqual(['FT-11']);
  await expect(page).toHaveURL(/priority=high/);
  await expect(page.locator('[data-filters-open]')).toHaveText(/Filters\s*· 1/);
});

test('on a phone New is a round button bottom right that opens the form; the header has none', async ({ page }) => {
  await open(page);
  if (await desktopUnchanged(page)) return;
  await expect.poll(() => shown(page)).toHaveLength(3);
  await expect(page.locator('.lhead [data-new-ticket-open]')).toHaveCount(0);
  const fab = page.getByRole('button', { name: 'New ticket' });
  await expect(fab).toBeVisible();
  const box = await fab.boundingBox();
  const vp = page.viewportSize();
  expect(box).not.toBeNull();
  expect(vp).not.toBeNull();
  if (box && vp) {
    expect(Math.round(box.width)).toBeGreaterThanOrEqual(44);
    expect(Math.round(box.height)).toBeGreaterThanOrEqual(44);
    expect(box.x + box.width).toBeGreaterThan(vp.width - 40);
    expect(box.y + box.height).toBeGreaterThan(vp.height - 60);
    expect(box.y + box.height).toBeLessThanOrEqual(vp.height);
  }
  await fab.click();
  const dlg = page.getByRole('dialog', { name: 'New ticket' });
  await expect(dlg).toBeVisible();
  // the same full form as the desktop pane (FT-670), every control a 44 px target
  await expect(dlg.getByRole('combobox', { name: /^Parent epic/ })).toBeVisible();
  for (const el of await dlg.locator('[data-new-ticket] :is(input:not([type="radio"]), select, textarea, .kchip, button)').all()) {
    const b = await el.boundingBox();
    if (b) expect(Math.round(b.height), await el.evaluate((e) => e.outerHTML.slice(0, 80))).toBeGreaterThanOrEqual(44);
  }
});

test('on a phone the lane pills stay on one row that scrolls on its own, fading at the edge; the page never scrolls sideways', async ({ page }) => {
  await open(page);
  if (await desktopUnchanged(page)) return;
  await expect.poll(() => shown(page)).toHaveLength(3);
  const tops = await page.locator('[data-lanes] button').evaluateAll((els) => els.map((e) => Math.round(e.getBoundingClientRect().top)));
  expect(tops.length).toBe(6);
  expect(new Set(tops).size).toBe(1);
  const lanes = await page.locator('[data-lanes]').evaluate((e) => {
    const cs = getComputedStyle(e);
    return { sw: e.scrollWidth, cw: e.clientWidth, ox: cs.overflowX, mask: cs.maskImage || cs.getPropertyValue('-webkit-mask-image') };
  });
  expect(lanes.ox).toBe('auto');
  expect(lanes.mask).toContain('gradient');
  expect(lanes.sw).toBeGreaterThanOrEqual(lanes.cw);
  const sideways = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  expect(sideways).toBeLessThanOrEqual(1);
});

// ---- the split view (FT-656) ----

test('a row opens its ticket: beside the list on a wide window, on its own page on a phone', async ({ page }) => {
  await open(page);
  await filterBy(page, 'Priority', 'high');
  await expect.poll(() => shown(page)).toEqual(['FT-11']);
  await page.locator('[data-ticket="FT-11"]').click();
  await expect(page).toHaveURL(/\/i\/FT-11$/);
  if (wide(page)) {
    // the list stays, with its filter; the ticket opens in the right pane and its row is marked
    const pane = page.locator('[data-ticket-pane]');
    await expect(pane).toContainText('FT-11');
    await expect(page.locator('[data-ticket="FT-11"]')).toHaveAttribute('aria-current', 'true');
    await expect(page.getByRole('combobox', { name: 'Priority' })).toHaveValue('high');
    await page.goBack();
    await expect(page).toHaveURL(/\/views\?kind=task&priority=high$/);
    await expect(page.locator('[data-ticket-pick]')).toBeVisible();
    await expect(page.locator('[data-ticket="FT-11"]')).not.toHaveAttribute('aria-current', 'true');
  } else {
    // a phone: the ticket page alone, and Back returns to the list as it was
    await expect(page.locator('[data-ticket-list]')).toHaveCount(0);
    await page.goBack();
    await expect(page).toHaveURL(/\/views\?kind=task&priority=high$/);
    await expect.poll(() => shown(page)).toEqual(['FT-11']);
  }
});

test('a ticket address opened directly on a wide window shows the list beside it; a phone shows the ticket alone', async ({ page }) => {
  await openShell(page, '/i/FT-13', { items: items(), head: 30 });
  if (wide(page)) {
    await expect.poll(() => shown(page)).toEqual(['FT-11', 'FT-13', 'FT-12']);
    await expect(page.locator('[data-ticket="FT-13"]')).toHaveAttribute('aria-current', 'true');
    await expect(page.locator('[data-ticket-pane]')).toContainText('FT-13');
    // a Codex article still opens on its own page
    await page.goto('/i/CDX-1');
    await expect(page.locator('[data-ticket-list]')).toHaveCount(0);
  } else {
    await expect(page.locator('[data-ticket-list]')).toHaveCount(0);
    await expect(page.getByRole('main')).toContainText('FT-13');
  }
});

// ---- the resizable split (FT-669) and New in the pane (FT-670): wide windows only ----

/** A phone has no split: no line to drag, and New opens the sheet, not a pane (true: the test is done). */
async function phoneKeepsSheet(page: Page): Promise<boolean> {
  if (wide(page)) return false;
  await expect(page.locator('[data-split-handle]')).toHaveCount(0);
  await expect(page.locator('[data-ticket-pane]')).toHaveCount(0);
  return true;
}

test('the line between the list and the pane drags, moves with the keys, resets on a double-click and is remembered', async ({ page }) => {
  await openShell(page, '/i/FT-13', { items: items(), head: 30 });
  if (await phoneKeepsSheet(page)) return;
  const line = page.getByRole('separator', { name: 'Resize the ticket list' });
  await expect(line).toHaveAttribute('aria-orientation', 'vertical');
  await expect(line).toHaveAttribute('aria-valuemin', '380');
  await expect(line).toHaveAttribute('aria-valuenow', '480');
  const list = page.locator('[data-ticket-list]');
  const listWidth = async () => Math.round((await list.boundingBox())?.width ?? 0);
  expect(await listWidth()).toBe(480);

  // a drag 100 px to the right widens the list, and selects no text on the way
  const b = await line.boundingBox();
  expect(b).not.toBeNull();
  const x = b!.x + b!.width / 2;
  const y = b!.y + b!.height / 2;
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x + 50, y, { steps: 4 });
  await page.mouse.move(x + 100, y, { steps: 4 });
  await page.mouse.up();
  await expect(line).toHaveAttribute('aria-valuenow', '580');
  expect(await listWidth()).toBe(580);
  expect(await page.evaluate(() => String(getSelection() ?? ''))).toBe('');

  // the keys: Left 16 px, Shift+Left 64, Home the least, End as far as the pane allows
  await line.focus();
  await page.keyboard.press('ArrowLeft');
  await expect(line).toHaveAttribute('aria-valuenow', '564');
  await page.keyboard.press('Shift+ArrowLeft');
  await expect(line).toHaveAttribute('aria-valuenow', '500');
  await page.keyboard.press('Home');
  await expect(line).toHaveAttribute('aria-valuenow', '380');
  expect(await listWidth()).toBe(380);
  await page.keyboard.press('End');
  const max = await line.getAttribute('aria-valuemax');
  await expect(line).toHaveAttribute('aria-valuenow', max ?? '');
  expect(Math.round((await page.locator('[data-ticket-pane]').boundingBox())?.width ?? 0)).toBeGreaterThanOrEqual(420);

  // kept on this device
  await page.keyboard.press('Home');
  await page.keyboard.press('ArrowRight');
  await expect(line).toHaveAttribute('aria-valuenow', '396');
  await page.reload();
  await expect(line).toHaveAttribute('aria-valuenow', '396');
  expect(await listWidth()).toBe(396);

  // a double-click puts it back
  await line.dblclick();
  await expect(line).toHaveAttribute('aria-valuenow', '480');
  await page.reload();
  await expect(line).toHaveAttribute('aria-valuenow', '480');
});

test('New fills the right pane, the address keeps it, and Escape goes back to the ticket shown before', async ({ page }) => {
  await openShell(page, '/i/FT-13', { items: items(), head: 30 });
  if (await phoneKeepsSheet(page)) return;
  const pane = page.locator('[data-ticket-pane]');
  await expect(pane).toContainText('FT-13');
  await page.getByRole('button', { name: 'New ticket' }).click();
  await expect(pane.getByRole('heading', { name: 'New ticket' })).toBeVisible();
  await expect(page).toHaveURL(/\/views\?kind=task&new=1$/);
  // no sheet on a wide window, and the list stays
  await expect(page.getByRole('dialog', { name: 'New ticket' })).toHaveCount(0);
  await expect.poll(() => shown(page)).toEqual(['FT-11', 'FT-13', 'FT-12']);
  // the cursor starts in the subject; with nothing typed Escape goes straight back
  await expect(pane.getByRole('textbox', { name: /^Subject/ })).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(page).toHaveURL(/\/i\/FT-13$/);
  await expect(pane).toContainText('FT-13');
  await expect(pane.locator('[data-new-ticket]')).toHaveCount(0);
});

test('the New form survives a reload, says what it still needs, and asks before dropping what was typed', async ({ page }) => {
  await openShell(page, '/views?kind=task&new=1', { items: items(), head: 30 });
  if (await phoneKeepsSheet(page)) {
    // a phone: new=1 opens the sheet with the same form
    await expect(page.getByRole('dialog', { name: 'New ticket' }).locator('[data-new-ticket]')).toBeVisible();
    return;
  }
  const form = page.locator('[data-ticket-pane] [data-new-ticket]');
  await expect(form).toBeVisible();
  const create = form.getByRole('button', { name: 'Create' });
  const missing = form.locator('[data-new-ticket-missing]');
  await expect(create).toBeDisabled();
  await expect(missing).toContainText('a subject');

  // 80 characters at most, counted
  const subject = form.getByRole('textbox', { name: /^Subject/ });
  await subject.fill('x'.repeat(90));
  await expect(subject).toHaveValue('x'.repeat(80));
  await expect(form.getByTestId('subject-count')).toHaveText('80/80');
  await subject.fill('Order synthetic fence posts');
  await expect(create).toBeEnabled();
  await expect(missing).toHaveCount(0);

  // a waiting status needs what it waits on
  const status = form.getByRole('combobox', { name: /^Status/ });
  await status.selectOption('waiting');
  await expect(create).toBeDisabled();
  await expect(missing).toContainText('what it is waiting on');
  await form.getByRole('textbox', { name: /^Waiting on/ }).fill('owner');
  await expect(create).toBeEnabled();

  // the statuses are the kind's own, as words; a kind without the picked one goes to its default
  await form.getByRole('radio', { name: 'Idea' }).check();
  await expect(status).toHaveValue('new');
  await expect(status.locator('option')).toHaveText(['New (default)', 'Exploring', 'Parked', 'Promoted', 'Dropped']);
  await expect(form.locator('.kchip [data-kind-icon="idea"]')).toHaveCount(1);

  // Cancel with something typed asks; No keeps the form as it was
  page.once('dialog', (d) => void d.dismiss());
  await form.locator('[data-new-ticket-cancel]').click();
  await expect(form).toBeVisible();
  await expect(subject).toHaveValue('Order synthetic fence posts');

  // so does a row clicked in the list
  page.once('dialog', (d) => void d.dismiss());
  await page.locator('[data-ticket="FT-11"]').click();
  await expect(page).toHaveURL(/new=1/);
  await expect(form).toBeVisible();

  // Escape, and Yes: the empty pane, and the address drops new=1
  await subject.focus();
  page.once('dialog', (d) => void d.accept());
  await page.keyboard.press('Escape');
  await expect(form).toHaveCount(0);
  await expect(page.locator('[data-ticket-pick]')).toBeVisible();
  await expect(page).toHaveURL(/\/views\?kind=task$/);
});

test('Create in the pane sends every field, then opens the new ticket beside the list and marks its row', async ({ page }) => {
  const state = await open(page);
  if (await phoneKeepsSheet(page)) return;
  await page.getByRole('button', { name: 'New ticket' }).click();
  const form = page.locator('[data-ticket-pane] [data-new-ticket]');
  await form.getByRole('textbox', { name: /^Subject/ }).fill('Fix the synthetic shed door');
  await form.getByRole('radio', { name: 'Bug' }).check();
  await form.getByRole('combobox', { name: /^Status/ }).selectOption('confirmed');
  await form.getByRole('combobox', { name: /^Priority/ }).selectOption('high');
  await form.getByRole('combobox', { name: /^Category/ }).selectOption('home');
  // the parent epic: open epics, found by words
  const epic = form.getByRole('combobox', { name: /^Parent epic/ });
  await form.getByRole('searchbox', { name: 'Find an epic' }).fill('garden');
  await expect(epic.locator('option')).toHaveText(['No epic', 'FT-10 · Synthetic garden project']);
  await epic.selectOption('FT-10');
  await form.getByRole('textbox', { name: /^Tags/ }).fill('Shed, spring repair, Extra_hardware');
  await form.locator('input[type="date"]').fill('2026-12-20');
  await form.getByRole('textbox', { name: /^Description/ }).fill('Synthetic **notes**.');
  await form.getByRole('button', { name: 'Create' }).click();
  await expect(page).toHaveURL(/\/i\/FT-21$/);
  const plan = state.commands.find((c) => c.mode === 'plan');
  expect(plan?.ops).toEqual([
    {
      op: 'create',
      kind: 'bug',
      parent: 'FT-10',
      fields: {
        subject: 'Fix the synthetic shed door',
        status: 'confirmed',
        priority: 'high',
        category: 'home',
        tags: ['shed', 'spring', 'repair', 'extra-hardware'],
        due: '2026-12-20',
        body: 'Synthetic **notes**.',
      },
    },
  ]);
  // the new ticket's row is marked and in view; Back is the list, not the form again
  const row = page.locator('[data-ticket="FT-21"]');
  await expect(row).toHaveAttribute('aria-current', 'true');
  await expect(row).toBeInViewport();
  await page.goBack();
  await expect(page).toHaveURL(/\/views\?kind=task$/);
  await expect(page.locator('[data-new-ticket]')).toHaveCount(0);
});

test('epics in the form are listed by number, the highest first, and the find box keeps that order', async ({ page }) => {
  const epics = [69, 688, 7, 70].map((n, k): MockItem => ({ id: `FT-${n}`, kind: 'epic', title: `${'bdac'[k]} synthetic epic`, status: 'active', tags: [], updated: 1_760_000_000_000, v: 'v:1', seq: 100 + k }));
  await openShell(page, '/views?kind=task', { items: epics, head: 200 });
  await page.getByRole('button', { name: 'New ticket' }).click();
  const form = page.locator('[data-new-ticket]');
  const options = form.getByRole('combobox', { name: /^Parent epic/ }).locator('option');
  await expect(options).toHaveText(['No epic', 'FT-688 · d synthetic epic', 'FT-70 · c synthetic epic', 'FT-69 · b synthetic epic', 'FT-7 · a synthetic epic']);
  await form.getByRole('searchbox', { name: 'Find an epic' }).fill('ft-6');
  await expect(options).toHaveText(['No epic', 'FT-688 · d synthetic epic', 'FT-69 · b synthetic epic']);
});

// ---- every ticket kind, Hide FlynnOS sub-categories, and the stored copy's format ----

const mixed = (): MockItem[] => [
  ...items(),
  row(15, 'bug', 'Synthetic kernel bug', { category: 'flynnos.kernel', priority: 'urgent', parent: 'FT-20' }),
  row(16, 'idea', 'Synthetic idea for the shed', { status: 'new', category: 'home' }),
];

test('every ticket kind is listed (an epic as its group heading), and Kind narrows it', async ({ page }) => {
  await openShell(page, '/views?kind=task', { items: mixed(), head: 30 });
  await expect.poll(() => shown(page)).toEqual(['FT-11', 'FT-15', 'FT-13', 'FT-16', 'FT-12']);
  await expect(page.locator('[data-ticket="FT-10"]')).toHaveCount(0);
  await filterBy(page, 'Kind', 'bug', 'Bug');
  await expect.poll(() => shown(page)).toEqual(['FT-15']);
  await expect(page).toHaveURL(/type=bug/);
  await filterBy(page, 'Kind', 'idea', 'Idea');
  await expect.poll(() => shown(page)).toEqual(['FT-16']);
  // Epic shows the epics themselves as rows
  await filterBy(page, 'Kind', 'epic', 'Epic');
  await expect.poll(() => shown(page)).toEqual(['FT-20', 'FT-10']);
  await filterBy(page, 'Kind', '', 'All');
  await expect.poll(() => shown(page)).toHaveLength(5);
  await expect(page).not.toHaveURL(/type=/);
});

test('one kind on its own: Kind Idea from a bookmark shows the open ideas (status new), with the kind on the chip', async ({ page }) => {
  await openShell(page, '/views?kind=task&type=idea', { items: mixed(), head: 30 });
  // lane All and the default Open status: an idea's `new` counts as open
  await expect.poll(() => shown(page)).toEqual(['FT-16']);
  await expect(page.locator('[data-lane="ideas"]')).toHaveText(/Backlog\s*1/);
  if (wide(page)) {
    const kind = page.getByRole('combobox', { name: 'Kind' });
    await expect(kind).toHaveValue('idea');
    await expect(kind.locator('option:checked')).toHaveText('Idea');
    await expect(page.locator('[data-tickets-controls] [data-kind-icon="idea"]')).toBeVisible();
  } else {
    await expect(page.locator('[data-filters-open]')).toHaveText(/Filters\s*· 1/);
  }
  await page.reload();
  await expect(page).toHaveURL(/type=idea/);
  await expect.poll(() => shown(page)).toEqual(['FT-16']);
});

test('each row names its kind by an icon with an accessible name and a hover title (FT-666)', async ({ page }) => {
  await openShell(page, '/views?kind=task', { items: mixed(), head: 30 });
  await expect.poll(() => shown(page)).toHaveLength(5);
  for (const [id, word] of [
    ['FT-11', 'Task'],
    ['FT-15', 'Bug'],
    ['FT-16', 'Idea'],
  ]) {
    const icon = page.locator(`[data-ticket="${id}"]`).getByRole('img', { name: word, exact: true });
    await expect(icon).toBeVisible();
    await expect(icon.locator('title')).toHaveText(word);
  }
  // the kind word itself is not in the row any more: the icon stands for it
  await expect(page.locator('[data-ticket="FT-15"] .meta')).not.toContainText('bug');
});

test('the filters offer All everywhere, one Open, status groups in words and every kind in order (FT-667)', async ({ page }) => {
  await openShell(page, '/views?kind=task', { items: mixed(), head: 30 });
  await expect.poll(() => shown(page)).toHaveLength(5);
  const status = ['Open', 'All', 'Blocked', 'Backlog', 'To do', 'Active', 'Waiting', 'Done', 'Canceled'];
  const kinds = ['All', 'Epic', 'Task', 'Build', 'Bug', 'Idea', 'Question', 'Chore', 'Errand', 'Maintenance', 'Purchase'];
  if (wide(page)) {
    await expect(page.getByRole('combobox', { name: 'Status' }).locator('option')).toHaveText(status);
    await expect(page.getByRole('combobox', { name: 'Kind' }).locator('option')).toHaveText(kinds);
    await expect(page.getByRole('combobox', { name: 'Priority' }).locator('option').first()).toHaveText('All');
    // Area groups FlynnOS with its sub-areas
    const area = page.getByRole('combobox', { name: 'Area' });
    await expect(area.locator('option').first()).toHaveText('All');
    await expect(area.locator('optgroup')).toHaveCount(1);
    await expect(area.locator('optgroup option')).toHaveText(['flynnos', 'flynnos.kernel']);
    // Hide FlynnOS leaves its areas out of the list
    await page.getByRole('switch', { name: 'Hide FlynnOS' }).check();
    await expect(area.locator('option')).toHaveText(['All', 'home']);
  } else {
    await page.locator('[data-filters-open]').click();
    const sheet = sheetOf(page);
    await expect(sheet.getByRole('group', { name: 'Status' }).getByRole('button')).toHaveText(status);
    await expect(sheet.getByRole('group', { name: 'Kind' }).getByRole('button')).toHaveText(kinds);
    await expect(sheet.getByRole('group', { name: 'Priority' }).getByRole('button').first()).toHaveText('All');
    await expect(sheet.getByRole('group', { name: 'Area' }).getByRole('button').first()).toHaveText('All');
    // the Kind chips carry the kind's icon beside the word
    await expect(sheet.getByRole('group', { name: 'Kind' }).locator('[data-kind-icon="bug"]')).toHaveCount(1);
    await page.keyboard.press('Escape');
  }
});

test('Hide FlynnOS hides the flynnos sub-categories too', async ({ page }) => {
  await openShell(page, '/views?kind=task', { items: mixed(), head: 30 });
  await expect.poll(() => shown(page)).toContain('FT-15');
  await page.getByRole('switch', { name: 'Hide FlynnOS' }).check();
  await expect.poll(() => shown(page)).toEqual(['FT-11', 'FT-16', 'FT-12']);
});

test('a copy stored by an older build (no parent kept) is dropped and listed again', async ({ page }) => {
  await open(page);
  await expect.poll(() => groups(page)).toEqual(['FT-10', 'FT-20', 'none']);
  // what an older build kept: rows without category, priority or parent, and
  // a marker with no format, at the server's own epoch and head
  await page.evaluate(
    () =>
      new Promise<void>((resolve, reject) => {
        const req = indexedDB.open('flynn-index');
        req.onerror = () => reject(new Error('no database'));
        req.onsuccess = () => {
          const db = req.result;
          const tx = db.transaction(['rows', 'meta'], 'readwrite');
          const rows = tx.objectStore('rows');
          const all = rows.getAll();
          all.onsuccess = () => {
            for (const r of all.result as Record<string, unknown>[]) {
              delete r.parent;
              delete r.category;
              delete r.priority;
              rows.put(r);
            }
          };
          tx.objectStore('meta').put({ epoch: 'e1', head: 30, at: Date.now() }, 'marker');
          tx.oncomplete = () => {
            db.close();
            resolve();
          };
          tx.onerror = () => reject(new Error('write failed'));
        };
      }),
  );
  await page.reload();
  // the old copy is not trusted: a full listing brings the epics back
  await expect.poll(() => groups(page)).toEqual(['FT-10', 'FT-20', 'none']);
  await expect.poll(() => shown(page)).toEqual(['FT-11', 'FT-13', 'FT-12']);
});

test('a refused Create gives the reason the server gave and keeps the form', async ({ page }) => {
  const state = await open(page);
  if (await phoneKeepsSheet(page)) return;
  await page.getByRole('button', { name: 'New ticket' }).click();
  const form = page.locator('[data-ticket-pane] [data-new-ticket]');
  const subject = form.getByRole('textbox', { name: /^Subject/ });
  await subject.fill('Fix the synthetic gate');
  state.planRefuse = { status: 422, error: 'invalid_argument', problems: ['a synthetic reason'] };
  await form.getByRole('button', { name: 'Create' }).click();
  await expect(form.locator('[data-new-ticket-error]')).toHaveText('The server refused this: a synthetic reason. Nothing was written.');
  await expect(subject).toHaveValue('Fix the synthetic gate');
});

// ---- every epic shows, also with no tickets to show (FT-689) ----

const epics = (): MockItem[] => [
  row(60, 'epic', 'Synthetic attic epic', { status: 'todo', category: 'home' }),
  row(61, 'epic', 'Synthetic barn epic', { status: 'active', category: 'home', priority: 'high' }),
  row(62, 'epic', 'Synthetic core epic', { status: 'active', category: 'flynnos.kernel' }),
  row(63, 'epic', 'Synthetic done epic', { status: 'done', category: 'home' }),
  row(64, 'epic', 'Synthetic eaves epic', { status: 'todo', category: 'home', parent: 'FT-61' }),
  row(71, 'task', 'Synthetic finished barn job', { status: 'done', category: 'home', parent: 'FT-61' }),
  row(72, 'task', 'Synthetic core job', { status: 'todo', category: 'flynnos', parent: 'FT-62' }),
  row(73, 'task', 'Synthetic late job', { status: 'doing', category: 'home', parent: 'FT-63' }),
  row(74, 'task', 'Synthetic loose job', { status: 'todo', category: 'home' }),
];
const openEpics = (page: Page, path = '/views?kind=task', more: MockItem[] = []) =>
  openShell(page, path, { items: [...epics(), ...more], head: 200 });

test('every open epic heads a group, also an empty one, and says plainly why nothing is under it', async ({ page }) => {
  await openEpics(page);
  // by title, No epic last; the done epic heads its group only because an open ticket is in it
  await expect.poll(() => groups(page)).toEqual(['FT-60', 'FT-61', 'FT-62', 'FT-63', 'FT-64', 'none']);
  await expect(page.getByRole('button', { name: 'Synthetic attic epic (FT-60), 0 tickets' })).toBeVisible();
  await expect(page.locator('[data-group-empty="FT-60"]')).toHaveText('No tickets yet');
  await expect(page.locator('[data-group-empty="FT-61"]')).toHaveText('Its 1 ticket does not match the filters');
  // an epic under another epic has its own heading, which names the parent; it is never a row as well
  await expect(page.locator('[data-group="FT-64"]')).toContainText(/FT-64\s*in FT-61/);
  await expect.poll(() => shown(page)).toEqual(['FT-72', 'FT-73', 'FT-74']);
  // 4 open epics and 3 open tickets of 9; the done epic is only context
  await expect(page.locator('[data-views-footer]')).toContainText('7 of 9 shown');
  await expect(page.locator('[data-tickets-count]')).toHaveText('7');
  // folding hides the words too
  const fold = page.getByRole('button', { name: 'Synthetic attic epic (FT-60), 0 tickets' });
  await fold.click();
  await expect(fold).toHaveAttribute('aria-expanded', 'false');
  await expect(page.locator('[data-group-empty="FT-60"]')).toHaveCount(0);
});

test('an epic obeys the words, the filters, the lane pills and Hide FlynnOS', async ({ page }) => {
  await openEpics(page);
  await expect.poll(() => groups(page)).toHaveLength(6);
  const lanes = page.getByRole('group', { name: 'Lanes' });
  await expect(lanes.locator('[data-lane="all"]')).toHaveText(/All\s*7/);
  await expect(lanes.locator('[data-lane="progress"]')).toHaveText(/In progress\s*3/);
  await expect(lanes.locator('[data-lane="ready"]')).toHaveText(/Ready\s*4/);
  // in progress: two epics and one ticket (whose epic is done, and heads it all the same)
  await lanes.locator('[data-lane="progress"]').click();
  await expect.poll(() => groups(page)).toEqual(['FT-61', 'FT-62', 'FT-63']);
  await expect(page.locator('[data-views-footer]')).toContainText('3 of 9 shown');
  await lanes.locator('[data-lane="all"]').click();
  // Hide FlynnOS takes the FlynnOS epic and its ticket away
  const hide = page.getByRole('switch', { name: 'Hide FlynnOS' });
  await hide.check();
  await expect.poll(() => groups(page)).toEqual(['FT-60', 'FT-61', 'FT-63', 'FT-64', 'none']);
  await expect(page.locator('[data-views-footer]')).toContainText('5 of 9 shown · FlynnOS hidden');
  await hide.uncheck();
  await filterBy(page, 'Priority', 'high');
  await expect.poll(() => groups(page)).toEqual(['FT-61']);
  await filterBy(page, 'Priority', '', 'All');
  await filterBy(page, 'Status', 'done', 'Done');
  await expect.poll(() => groups(page)).toEqual(['FT-61', 'FT-63']);
  await expect(page.locator('[data-group-empty="FT-63"]')).toHaveText('Its 1 ticket does not match the filters');
  await filterBy(page, 'Status', '', 'Open');
  await page.getByRole('searchbox', { name: 'Search tickets' }).fill('attic');
  await expect.poll(() => groups(page)).toEqual(['FT-60']);
  await expect(page.locator('[data-tickets-count]')).toHaveText('1');
});

test('the number on the heading opens its epic, with the keyboard too; the open heading is marked', async ({ page }) => {
  await openEpics(page);
  const link = page.getByRole('link', { name: 'FT-60, open this epic: Synthetic attic epic' });
  await expect(link).toHaveText('FT-60');
  await expect(link).toHaveAttribute('href', '/i/FT-60');
  await expect(link).toHaveAttribute('title', 'Open this epic');
  // no control sits inside another, and a nested epic's parent is plain text outside the link
  await expect(page.locator('[data-group] :is(a, button) :is(a, button)')).toHaveCount(0);
  await expect(page.locator('[data-epic="FT-64"]')).toHaveText('FT-64');
  for (const how of ['click', 'Enter'] as const) {
    if (how === 'click') await link.click();
    else {
      await link.focus();
      await page.keyboard.press('Enter');
    }
    await expect(page).toHaveURL(/\/i\/FT-60$/);
    if (wide(page)) {
      await expect(page.locator('[data-ticket-pane]')).toContainText('FT-60');
      await expect(link).toHaveAttribute('aria-current', 'true');
      // opening it did not fold it
      await expect(page.locator('[data-group-empty="FT-60"]')).toBeVisible();
    }
    await page.goBack();
    await expect.poll(() => groups(page)).toHaveLength(6);
  }
});

test('anywhere else on the heading folds the group and opens nothing', async ({ page }) => {
  await openEpics(page, '/views?kind=task', [
    row(65, 'epic', 'Synthetic fence epic', { status: 'active', category: 'home', lane: 'needs_flynn', needs_you: true, parent: 'FT-61' }),
  ]);
  const head = page.locator('[data-group="FT-65"]');
  const fold = page.getByRole('button', { name: 'Synthetic fence epic (FT-65), 0 tickets' });
  await expect(fold).toHaveAttribute('aria-expanded', 'true');
  // the empty space before the count
  const plain = page.locator('[data-group="FT-60"]');
  const plainFold = page.getByRole('button', { name: 'Synthetic attic epic (FT-60), 0 tickets' });
  const n = await plain.locator('.n').boundingBox();
  await page.mouse.click(n!.x - 12, n!.y + n!.height / 2);
  await expect(plainFold).toHaveAttribute('aria-expanded', 'false');
  // mid-screen, clear of the floating New button
  await head.evaluate((e) => e.scrollIntoView({ block: 'center' }));
  let open = true;
  const folded = async (what: string) => {
    open = !open;
    await expect(fold, what).toHaveAttribute('aria-expanded', String(open));
    await expect(page, what).toHaveURL(/\/views\?kind=task$/);
  };
  // the middle of each part, by position: what a finger or a mouse hits there
  for (const part of ['.chev', '.gname', '.gid', '.gneed', '.n']) {
    const b = await head.locator(part).boundingBox();
    expect(b, part).not.toBeNull();
    await page.mouse.click(b!.x + b!.width / 2, b!.y + b!.height / 2);
    await folded(part);
  }
  // the keyboard: Enter and Space on the button
  await fold.focus();
  await page.keyboard.press('Enter');
  await folded('Enter');
  await page.keyboard.press('Space');
  await folded('Space');
  // Tab goes on to the number
  await page.keyboard.press('Tab');
  await expect(page.locator('[data-epic="FT-65"]')).toBeFocused();
});

test('on a phone the number is a 44 px target beside the fold button, in a heading no taller than that', async ({ page }) => {
  await openEpics(page);
  const link = await page.locator('[data-epic="FT-60"]').boundingBox();
  const fold = await page.locator('[data-group="FT-60"] .fold').boundingBox();
  const head = await page.locator('[data-group="FT-60"]').boundingBox();
  expect(link && fold && head).toBeTruthy();
  // side by side: the number starts where the button ends
  expect(link!.x).toBeGreaterThanOrEqual(fold!.x + fold!.width - 0.5);
  if (wide(page)) return;
  for (const b of [link!, fold!]) {
    expect(b.width).toBeGreaterThanOrEqual(43.5);
    expect(b.height).toBeGreaterThanOrEqual(43.5);
  }
  expect(head!.height).toBeLessThanOrEqual(46);
});

test('the number asks before a ticket being typed is lost', async ({ page }) => {
  await openEpics(page);
  if (await phoneKeepsSheet(page)) return;
  await page.getByRole('button', { name: 'New ticket' }).click();
  const subject = page.locator('[data-ticket-pane]').getByRole('textbox', { name: /^Subject/ });
  await subject.fill('Synthetic half-typed ticket');
  // folding a group loses nothing, so it does not ask
  await page.getByRole('button', { name: 'Synthetic attic epic (FT-60), 0 tickets' }).click();
  await expect(subject).toHaveValue('Synthetic half-typed ticket');
  let asked = 0;
  page.once('dialog', (d) => {
    asked += 1;
    void d.dismiss();
  });
  await page.locator('[data-epic="FT-60"]').click();
  expect(asked).toBe(1);
  await expect(page).toHaveURL(/new=1/);
  await expect(subject).toHaveValue('Synthetic half-typed ticket');
});

for (const layout of ['table', 'timeline', 'board'] as const) {
  test(`the ${layout} layout shows epics like any other ticket`, async ({ page }) => {
    await openEpics(page, `/views?kind=task&layout=${layout}`);
    await expect.poll(async () => (await shown(page)).sort()).toEqual(['FT-60', 'FT-61', 'FT-62', 'FT-64', 'FT-72', 'FT-73', 'FT-74']);
    await page.getByRole('switch', { name: 'Hide FlynnOS' }).check();
    await expect.poll(async () => (await shown(page)).sort()).toEqual(['FT-60', 'FT-61', 'FT-64', 'FT-73', 'FT-74']);
    await filterBy(page, 'Kind', 'epic', 'Epic');
    await expect.poll(async () => (await shown(page)).sort()).toEqual(['FT-60', 'FT-61', 'FT-64']);
  });
}

test('Kind Epic lists the epics as plain rows in one group, each once', async ({ page }) => {
  await openEpics(page, '/views?kind=task&type=epic');
  await expect.poll(() => groups(page)).toEqual(['epics']);
  await expect.poll(() => shown(page)).toEqual(['FT-64', 'FT-62', 'FT-61', 'FT-60']);
  await expect(page.locator('[data-views-footer]')).toContainText('4 of 9 shown');
  await expect(page.locator('[data-epic]')).toHaveCount(0);
});

test('an epic that needs Flynn is marked on its heading and counted; its pinned tickets are not called missing', async ({ page }) => {
  await openEpics(page, '/views?kind=task', [
    row(65, 'epic', 'Synthetic fence epic', { status: 'active', category: 'home', lane: 'needs_flynn', needs_you: true }),
    row(75, 'task', 'Synthetic fence choice', { status: 'waiting', category: 'home', lane: 'needs_flynn', needs_you: true, parent: 'FT-65' }),
  ]);
  const needs = page.getByRole('group', { name: 'Lanes' }).locator('[data-lane="needs"]');
  await expect(needs).toHaveText(/Needs you\s*2/);
  await needs.click();
  await expect.poll(() => groups(page)).toEqual(['needs', 'FT-65']);
  await expect.poll(() => shown(page)).toEqual(['FT-75']);
  await expect(page.locator('[data-group="FT-65"]')).toContainText('needs you');
  await expect(page.locator('[data-group-empty="FT-65"]')).toHaveText('1 ticket, under Needs you above');
  await expect(page.locator('[data-views-footer]')).toContainText('2 of 11 shown');
});

test('an epic made in the pane is marked and scrolled to in the list', async ({ page }) => {
  // enough rows that the new epic, last by title, starts out of sight
  const many = Array.from({ length: 30 }, (_, n) => row(100 + n, 'task', `Synthetic filler ${n}`, { status: 'todo', parent: 'FT-60' }));
  await openEpics(page, '/views?kind=task', many);
  if (await phoneKeepsSheet(page)) return;
  await page.getByRole('button', { name: 'New ticket' }).click();
  const form = page.locator('[data-ticket-pane] [data-new-ticket]');
  await form.getByRole('textbox', { name: /^Subject/ }).fill('Synthetic zinc roof epic');
  await form.getByRole('radio', { name: 'Epic' }).check();
  await form.getByRole('button', { name: 'Create' }).click();
  await expect(page).toHaveURL(/\/i\/FT-130$/);
  const head = page.locator('[data-epic="FT-130"]');
  await expect(head).toHaveAttribute('aria-current', 'true');
  await expect(head).toBeInViewport();
  await expect(page.locator('[data-group-empty="FT-130"]')).toHaveText('No tickets yet');
});

test('a ticket moved to Done on the board is closed, after a confirm', async ({ page }) => {
  const state = await openLayouts(page, '/views?kind=task&layout=board');
  page.once('dialog', (d) => void d.accept());
  await page.getByRole('combobox', { name: 'Move FT-31 to' }).selectOption('done');
  await expect.poll(() => state.commands.map((c) => c.mode)).toEqual(['plan', 'apply']);
  expect(state.commands[0]!.ops).toEqual([{ op: 'close', id: 'FT-31', status: 'done', expected_version: 'v:1' }]);
});

// Which tickets "Blocked on me" selects is the server's rule (portal_smart.rs
// holds it to the "Needs you" lane); here the two counts the page shows agree.
test('Blocked on me lists as many tickets as Needs you, blocker or not (FT-1677)', async ({ page }) => {
  const waits = [
    row(41, 'task', 'Synthetic pick', { status: 'todo', lane: 'needs_flynn', needs_you: true }),
    row(42, 'task', 'Synthetic FlynnOS pick', { status: 'todo', category: 'flynnos', lane: 'needs_flynn', needs_you: true }),
  ];
  await openShell(page, '/views?kind=task', {
    items: [...layoutItems(), ...waits],
    head: 60,
    smart: { filters: SMART_ALL, runs: { 'blocked-on-me': waits }, truncated: {} },
  });
  await expect(page.getByRole('region', { name: 'Needs you, 2 tickets' })).toBeVisible();
  await page.goto('/views?smart=blocked-on-me');
  await expect(page.locator('[data-smart-note]')).toContainText('Blocked on me: 2 matches');
});

test('a row says who made the ticket (FT-2010)', async ({ page }) => {
  const rows = [
    { id: 'FT-71', kind: 'task', title: 'Synthetic ask', status: 'todo', tags: [], updated: 1_760_000_000_000, v: 'v:1', seq: 71, created_by: 'flynn' },
    { id: 'FT-72', kind: 'task', title: 'Synthetic chore', status: 'todo', tags: [], updated: 1_760_000_000_000, v: 'v:1', seq: 72, created_by: 'desk-a' },
  ];
  await openShell(page, '/views?kind=task', { items: rows, head: 80 });
  await expect(page.locator('[data-ticket="FT-71"]')).toContainText('by Flynn');
  await expect(page.locator('[data-ticket="FT-72"]')).toContainText('by desk-a');
  await expect(page.locator('[data-ticket="FT-71"] [data-by="flynn"]')).toBeInViewport();
});

test('the table says who made each ticket (FT-2010)', async ({ page }) => {
  const rows = [row(71, 'task', 'Synthetic ask', { status: 'todo', created_by: 'flynn' })];
  await openShell(page, '/views?kind=task&layout=table', { items: rows, head: 80 });
  await expect(page.getByRole('table', { name: 'Tickets, table' }).locator('td.c-by')).toHaveText('Flynn');
});
