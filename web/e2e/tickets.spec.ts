import { expect, openShell, test } from './fixtures';
import type { MockItem } from './mockapi';

// Portal stage 2B (FT-542): the plain Tickets list at /views?kind=task. Search,
// filters (open by default), Hide FlynnOS (kept on this device), groups by
// parent project, and quick create through the command route. Runs at both
// sizes (desktop 1440 and phone 390). Every row is synthetic.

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

const open = (page: import('@playwright/test').Page) => openShell(page, '/views?kind=task', { items: items(), head: 30 });
const shown = (page: import('@playwright/test').Page) =>
  page.locator('[data-ticket]').evaluateAll((els) => els.map((e) => e.getAttribute('data-ticket')));
const groups = (page: import('@playwright/test').Page) =>
  page.locator('[data-group]').evaluateAll((els) => els.map((e) => e.getAttribute('data-group')));

test('the Tickets list shows open tickets grouped under their project, No project last', async ({ page }) => {
  await open(page);
  await expect(page.getByRole('main').getByRole('heading', { name: 'Tickets', exact: true })).toBeVisible();
  await expect.poll(() => groups(page)).toEqual(['FT-10', 'FT-20', 'none']);
  await expect.poll(() => shown(page)).toEqual(['FT-11', 'FT-13', 'FT-12']);
  await expect(page.getByRole('button', { name: 'Synthetic garden project (FT-10), 1 ticket' })).toHaveAttribute('aria-expanded', 'true');
  await expect(page.locator('[data-ticket="FT-11"]')).toHaveAttribute('href', '/i/FT-11');
  await expect(page.locator('[data-ticket="FT-11"]')).toContainText('high');
  // the done ticket is not open: left out until the status filter says All
  await expect(page.locator('[data-ticket="FT-14"]')).toHaveCount(0);
  await expect(page.locator('[data-views-footer]')).toContainText('3 of 4 tickets shown');
  // the layouts, smart filters and saved views are behind More
  await expect(page.getByRole('group', { name: 'Other layouts' })).toHaveCount(0);
});

test('a group folds shut and opens again', async ({ page }) => {
  await open(page);
  const head = page.getByRole('button', { name: 'Synthetic garden project (FT-10), 1 ticket' });
  await head.click();
  await expect(head).toHaveAttribute('aria-expanded', 'false');
  await expect.poll(() => shown(page)).toEqual(['FT-13', 'FT-12']);
  await head.click();
  await expect.poll(() => shown(page)).toEqual(['FT-11', 'FT-13', 'FT-12']);
});

test('the search box narrows by words and the address keeps them', async ({ page }) => {
  await open(page);
  await page.getByRole('searchbox', { name: 'Search tickets' }).fill('latch');
  await expect.poll(() => shown(page)).toEqual(['FT-12']);
  await expect.poll(() => groups(page)).toEqual(['none']);
  await expect(page).toHaveURL(/q=latch/);
  await page.getByRole('searchbox', { name: 'Search tickets' }).fill('zzzz');
  await expect(page.getByText('Nothing matches')).toBeVisible();
  await page.getByRole('button', { name: 'Clear the filters' }).click();
  await expect.poll(() => shown(page)).toEqual(['FT-11', 'FT-13', 'FT-12']);
});

test('status, priority and category filter the list', async ({ page }) => {
  await open(page);
  const status = page.getByRole('combobox', { name: 'Status' });
  await expect(status).toHaveValue('');
  await status.selectOption('all');
  await expect.poll(() => shown(page)).toEqual(['FT-11', 'FT-13', 'FT-14', 'FT-12']);
  await status.selectOption('doing');
  await expect.poll(() => shown(page)).toEqual(['FT-12']);
  await expect(page).toHaveURL(/status=doing/);
  await status.selectOption('');
  await page.getByRole('combobox', { name: 'Priority' }).selectOption('high');
  await expect.poll(() => shown(page)).toEqual(['FT-11']);
  await page.getByRole('combobox', { name: 'Priority' }).selectOption('');
  await page.getByRole('combobox', { name: 'Category' }).selectOption('flynnos');
  await expect.poll(() => shown(page)).toEqual(['FT-13']);
  // a reload comes back to the same filter
  await page.reload();
  await expect(page.getByRole('combobox', { name: 'Category' })).toHaveValue('flynnos');
  await expect.poll(() => shown(page)).toEqual(['FT-13']);
});

test('Hide FlynnOS is off at first, hides the FlynnOS tickets, and is remembered', async ({ page }) => {
  await open(page);
  const hide = page.getByRole('checkbox', { name: 'Hide FlynnOS' });
  await expect(hide).not.toBeChecked();
  await expect.poll(() => shown(page)).toContain('FT-13');
  await hide.check();
  await expect.poll(() => shown(page)).toEqual(['FT-11', 'FT-12']);
  // its project has nothing left to show, so its heading goes too
  await expect.poll(() => groups(page)).toEqual(['FT-10', 'none']);
  await page.reload();
  await expect(page.getByRole('checkbox', { name: 'Hide FlynnOS' })).toBeChecked();
  await expect.poll(() => shown(page)).toEqual(['FT-11', 'FT-12']);
  await page.getByRole('checkbox', { name: 'Hide FlynnOS' }).uncheck();
  await expect.poll(() => shown(page)).toEqual(['FT-11', 'FT-13', 'FT-12']);
});

test('New ticket makes a ticket through the command route and opens its page', async ({ page }) => {
  const state = await open(page);
  await page.getByRole('button', { name: 'New ticket' }).click();
  const dlg = page.getByRole('dialog', { name: 'New ticket' });
  await expect(dlg).toBeVisible();
  const create = dlg.getByRole('button', { name: 'Create' });
  // the subject is required
  await expect(create).toBeDisabled();
  await expect(dlg.getByLabel('Kind')).toHaveValue('task');
  await dlg.getByRole('textbox', { name: 'Subject' }).fill('Buy synthetic seed packets');
  await dlg.getByLabel('Priority').selectOption('normal');
  await dlg.getByLabel('Category').selectOption('home');
  await create.click();
  await expect(page).toHaveURL(/\/i\/FT-21$/);
  const plan = state.commands.find((c) => c.mode === 'plan');
  expect(plan?.ops).toEqual([{ op: 'create', kind: 'task', fields: { subject: 'Buy synthetic seed packets', category: 'home', priority: 'normal' } }]);
  expect(state.commands.some((c) => c.mode === 'apply' && typeof c.plan_id === 'string')).toBe(true);
});

test('More opens the other layouts, and a button comes back to the list', async ({ page }) => {
  await open(page);
  await page.getByRole('main').getByRole('button', { name: 'More', exact: true }).click();
  await page.getByRole('group', { name: 'Other layouts' }).getByRole('button', { name: 'Table' }).click();
  await expect(page.getByRole('table', { name: 'Tasks, table' })).toBeVisible();
  await expect(page).toHaveURL(/view=table/);
  await page.getByRole('button', { name: 'Back to the ticket list' }).click();
  await expect.poll(() => shown(page)).toEqual(['FT-11', 'FT-13', 'FT-12']);
  await expect(page).toHaveURL(/\/views\?kind=task$/);
});

test('Codex keeps the Views screen: no ticket controls there', async ({ page }) => {
  await openShell(page, '/views?kind=article', { items: [...items(), row(30, 'article', 'Synthetic notes article', { seq: 31 })], head: 40 });
  await expect(page.getByRole('main').getByRole('heading', { name: 'Views', exact: true })).toBeVisible();
  await expect(page.getByRole('list', { name: 'Codex articles, list' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'New ticket' })).toHaveCount(0);
  await expect(page.getByRole('checkbox', { name: 'Hide FlynnOS' })).toHaveCount(0);
});

test('the ticket controls are 44 px and the page does not scroll sideways', async ({ page }) => {
  await open(page);
  await expect.poll(() => shown(page)).toEqual(['FT-11', 'FT-13', 'FT-12']);
  const sizes = await page
    .locator('main [data-tickets-controls] select, main [data-tickets-controls] input, main [data-tickets-controls] .tick, main [data-tickets-controls] button, main [data-new-ticket-open], main [data-group], main [data-ticket]')
    .evaluateAll((els) =>
      els
        .filter((e) => !(e instanceof HTMLInputElement && e.type === 'checkbox'))
        .map((e) => [e.getAttribute('aria-label') ?? e.textContent ?? '', e.getBoundingClientRect().height] as const),
    );
  expect(sizes.length).toBeGreaterThan(8);
  for (const [name, h] of sizes) expect(h, name).toBeGreaterThanOrEqual(43.5);
  const wide = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  expect(wide).toBeLessThanOrEqual(1);
});

// ---- every ticket kind, Hide FlynnOS sub-categories, and the stored copy's format ----

const mixed = (): MockItem[] => [
  ...items(),
  row(15, 'bug', 'Synthetic kernel bug', { category: 'flynnos.kernel', priority: 'urgent', parent: 'FT-20' }),
  row(16, 'idea', 'Synthetic idea for the shed', { status: 'new', category: 'home' }),
];

test('every ticket kind is listed (not epics, which head the groups), and Kind narrows it', async ({ page }) => {
  await openShell(page, '/views?kind=task', { items: mixed(), head: 30 });
  await expect.poll(() => shown(page)).toEqual(['FT-11', 'FT-15', 'FT-13', 'FT-16', 'FT-12']);
  await expect(page.locator('[data-ticket="FT-10"]')).toHaveCount(0);
  const kind = page.getByRole('combobox', { name: 'Kind' });
  await kind.selectOption('bug');
  await expect.poll(() => shown(page)).toEqual(['FT-15']);
  await expect(page).toHaveURL(/type=bug/);
  await kind.selectOption('idea');
  await expect.poll(() => shown(page)).toEqual(['FT-16']);
  await kind.selectOption('');
  await expect.poll(() => shown(page)).toHaveLength(5);
});

test('Hide FlynnOS hides the flynnos sub-categories too', async ({ page }) => {
  await openShell(page, '/views?kind=task', { items: mixed(), head: 30 });
  await expect.poll(() => shown(page)).toContain('FT-15');
  await page.getByRole('checkbox', { name: 'Hide FlynnOS' }).check();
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
  // the old copy is not trusted: a full listing brings the projects back
  await expect.poll(() => groups(page)).toEqual(['FT-10', 'FT-20', 'none']);
  await expect.poll(() => shown(page)).toEqual(['FT-11', 'FT-13', 'FT-12']);
});
