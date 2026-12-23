import AxeBuilder from '@axe-core/playwright';
import type { Page } from '@playwright/test';
import { expect, openShell, pickByEnter, test } from './fixtures';
import { mockApi, newState, type MockItem, type MockState } from './mockapi';

// FT-691: a ticket an open ticket blocks says Blocked, worked out by the
// server from the links, in every layout and on its own page; Status has
// Blocked as a choice; and the New ticket form has Blocked by. The mock works
// the blockers out of its pages' links as the server does (the real rule is
// tested in Rust, crates/flynnosd/src/portal_find.rs). Every row is synthetic.

const T = 1_760_000_000_000;
const row = (n: number, kind: string, title: string, over: Partial<MockItem> = {}): MockItem => ({
  id: `FT-${n}`,
  kind,
  title,
  status: 'todo',
  tags: [],
  updated: T + n * 1000,
  v: 'v:4',
  seq: n,
  lane: 'todo',
  category: 'home',
  ...over,
});

const SLAB = 'Synthetic base: pour the slab';
const FRAME = 'Synthetic frame: put up the posts';

const rows = (): MockItem[] => [
  row(60, 'epic', 'Synthetic greenhouse', { status: 'active', lane: 'in_progress' }),
  row(61, 'epic', 'Synthetic workshop'),
  row(31, 'task', SLAB, { parent: 'FT-60', status: 'doing', lane: 'in_progress' }),
  row(32, 'build', FRAME, { parent: 'FT-60', priority: 'high', due: '2026-12-15' }),
  row(33, 'bug', 'Synthetic door sticks', { parent: 'FT-61', status: 'waiting', lane: 'blocked_waiting' }),
  row(34, 'task', 'Synthetic heater', { status: 'waiting', lane: 'needs_flynn', needs_you: true }),
  row(35, 'idea', 'Synthetic shelf', { status: 'new', lane: 'ideas' }),
];

const link = (no: number, i: MockItem) => ({ link: `LK-${no}`, ty: 'blocks', dir: 'in', says: 'blocked by', removable: true, id: i.id, kind: i.kind, title: i.title, status: i.status, closed: false });

/** A page for every row; FT-32 and the epic FT-61 wait for FT-31, and so does FT-34, which also needs Flynn. */
function details(items: MockItem[]): MockState['detail'] {
  const slab = items.find((i) => i.id === 'FT-31')!;
  return Object.fromEntries(
    items.map((i, n) => [
      i.id,
      {
        id: i.id,
        kind: i.kind,
        v: i.v,
        title: i.title,
        created: T,
        updated: T,
        closed: null,
        provenance: { by: 'flynn', prov: 'flynn' },
        fields: [
          { name: 'subject', type: 'text', value: i.title, prov: 'flynn' },
          { name: 'status', type: 'enum', value: i.status, prov: 'flynn' },
        ],
        parent: null,
        children: [],
        links: ['FT-32', 'FT-34', 'FT-61'].includes(i.id) ? [link(200 + n, slab)] : [],
        attachments: [],
        history: [],
        comments: [],
      },
    ]),
  );
}

const open = (page: Page, path = '/views?kind=task', items = rows(), over: Partial<MockState> = {}) =>
  openShell(page, path, { items, detail: details(items), head: 200, ...over });

const wide = (page: Page) => (page.viewportSize()?.width ?? 0) >= 1100;
const ids = (page: Page) => page.locator('[data-ticket]').evaluateAll((els) => els.map((e) => e.getAttribute('data-ticket')));
const groups = (page: Page) => page.locator('[data-group]').evaluateAll((els) => els.map((e) => e.getAttribute('data-group')));
const mark = (page: Page, id: string) => page.locator(`[data-ticket="${id}"] [data-blocked]`);
const itemPage = (page: Page) => (wide(page) ? page.locator('[data-ticket-pane]') : page.getByRole('main'));
const planned = (s: MockState) => s.commands.filter((c) => c.mode === 'plan').map((c) => c.ops);

async function status(page: Page, value: string, label: string) {
  if (wide(page)) {
    await page.getByRole('combobox', { name: 'Status' }).selectOption(value);
    return;
  }
  await page.locator('[data-filters-open]').click();
  const sheet = page.getByRole('dialog', { name: 'Filters' });
  await sheet.getByRole('group', { name: 'Status' }).getByRole('button', { name: label, exact: true }).click();
  await sheet.getByRole('button', { name: /^Show \d+ tickets?$/ }).click();
  await expect(sheet).toBeHidden();
}

// ---- the mark ----

test('a blocked row says Blocked beside its own status, in words that name the blocker', async ({ page }) => {
  await open(page);
  await expect(mark(page, 'FT-32')).toHaveText('Blocked by FT-31');
  await expect(mark(page, 'FT-32')).toHaveAttribute('title', 'Blocked by FT-31');
  await expect(mark(page, 'FT-32')).toBeVisible();
  // its own status stays
  await expect(page.locator('[data-ticket="FT-32"] .meta')).toContainText('todo');
  // one that needs Flynn stays in Needs you, and is marked too
  await expect(mark(page, 'FT-34')).toHaveCount(1);
  // waiting is a status, not blocked; and the blocker itself is free
  for (const id of ['FT-31', 'FT-33', 'FT-35']) await expect(mark(page, id)).toHaveCount(0);
  expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth)).toBeLessThanOrEqual(1);
});

test('Table, Board and Timeline show the mark too', async ({ page }) => {
  await open(page, '/views?kind=task&layout=table');
  const tr = (id: string) => page.locator('[data-ticket-table] tr', { has: page.locator(`[data-ticket="${id}"]`) });
  await expect(tr('FT-32').locator('[data-blocked]')).toHaveText('Blocked by FT-31');
  await expect(tr('FT-32')).toContainText('todo');
  await expect(tr('FT-61').locator('[data-blocked]')).toHaveCount(1);
  await expect(tr('FT-31').locator('[data-blocked]')).toHaveCount(0);

  await page.goto('/views?kind=task&layout=board');
  await expect(page.locator('[data-card="FT-32"] [data-blocked]')).toHaveText('Blocked by FT-31');
  // the card stays in the column of its own status
  await expect(page.locator('[data-board-col="todo"] [data-card="FT-32"]')).toHaveCount(1);
  await expect(page.locator('[data-card="FT-31"] [data-blocked]')).toHaveCount(0);

  await page.goto('/views?kind=task&layout=timeline');
  const li = (id: string) => page.locator('[data-ticket-timeline] li.it', { has: page.locator(`[data-ticket="${id}"]`) });
  // dated and not dated; on a phone as well
  for (const id of ['FT-32', 'FT-61']) {
    await expect(li(id).locator('[data-blocked]')).toBeVisible();
    await expect(li(id).locator('[data-blocked]')).toHaveText('Blocked by FT-31');
  }
  await expect(li('FT-31').locator('[data-blocked]')).toHaveCount(0);
  expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth)).toBeLessThanOrEqual(1);
});

test('a blocked epic says so on its heading; a click on the mark folds, only the number opens', async ({ page }) => {
  await open(page);
  const head = page.locator('[data-group="FT-61"]');
  await expect(head.locator('[data-blocked]')).toHaveText('Blocked by FT-31');
  await expect(page.locator('[data-group="FT-60"] [data-blocked]')).toHaveCount(0);
  const fold = head.getByRole('button');
  await head.evaluate((e) => e.scrollIntoView({ block: 'center' }));
  await expect(fold).toHaveAttribute('aria-expanded', 'true');
  // the button lies over the mark, so it carries the mark's words for the mouse
  await expect(fold).toHaveAttribute('title', 'Blocked by FT-31');
  const b = (await head.locator('[data-blocked]').boundingBox())!;
  await page.mouse.click(b.x + b.width / 2, b.y + b.height / 2);
  await expect(fold).toHaveAttribute('aria-expanded', 'false');
  await expect(page).toHaveURL(/\/views\?kind=task$/);
  await page.locator('[data-epic="FT-61"]').click();
  await expect(page).toHaveURL(/\/i\/FT-61$/);
});

test('the ticket page names what blocks it, as links', async ({ page }) => {
  await open(page, '/i/FT-32');
  const line = itemPage(page).getByTestId('blocked-by');
  await expect(line.locator('[data-blocked]')).toBeVisible();
  const to = line.getByRole('link', { name: `FT-31 ${SLAB}` });
  await expect(to).toHaveAttribute('href', '/i/FT-31');
  if (!wide(page)) expect(Math.round((await to.boundingBox())!.height)).toBeGreaterThanOrEqual(44);
  expect((await new AxeBuilder({ page }).include('[data-testid="blocked-by"]').analyze()).violations).toEqual([]);
  await to.click();
  await expect(page).toHaveURL(/\/i\/FT-31$/);
  await expect(itemPage(page).getByRole('heading', { level: 1 })).toContainText(SLAB);
  // the blocker is not blocked itself
  await expect(page.getByTestId('blocked-by')).toHaveCount(0);
});

test('a blocker that may not be named is only counted', async ({ page }) => {
  const items = rows();
  items.find((i) => i.id === 'FT-32')!.other_blockers = 2;
  Object.assign(items.find((i) => i.id === 'FT-35')!, { other_blockers: 1 });
  const state = await open(page, '/views?kind=task', items);
  await expect(mark(page, 'FT-32')).toHaveText('Blocked by FT-31 and 2 more');
  await expect(mark(page, 'FT-35')).toHaveText('Blocked by 1 not shown here');
  Object.assign(state.detail['FT-32'] as object, { other_blockers: 2 });
  await page.goto('/i/FT-32');
  await expect(itemPage(page).getByTestId('blocked-by')).toContainText('and 2 more not shown here');
});

// ---- the filter and the pills ----

test('Status has Blocked: it is kept in the address and works with the other filters', async ({ page }) => {
  await open(page);
  await status(page, 'blocked', 'Blocked');
  await expect(page).toHaveURL(/status=blocked/);
  await expect.poll(() => ids(page)).toEqual(['FT-34', 'FT-32']);
  await expect.poll(() => groups(page)).toEqual(['needs', 'FT-60', 'FT-61']);
  // FT-32, FT-34 and the epic FT-61
  await expect(page.locator('[data-tickets-count]')).toHaveText('3');
  await expect(page.locator('[data-views-footer]')).toContainText('3 of 7 shown');
  await page.reload();
  await expect.poll(() => ids(page)).toEqual(['FT-34', 'FT-32']);
  if (wide(page)) await expect(page.getByRole('combobox', { name: 'Status' })).toHaveValue('blocked');
  await page.goto('/views?kind=task&status=blocked&priority=high');
  await expect.poll(() => ids(page)).toEqual(['FT-32']);
  await page.goto('/views?kind=task&status=blocked&layout=board');
  await expect(page.locator('[data-card]')).toHaveCount(3);
});

test('the pill reads "Blocked or waiting", Needs you keeps winning, and each count is what the pill shows', async ({ page }) => {
  await open(page);
  const pill = (k: string) => page.locator(`[data-lanes] [data-lane="${k}"]`);
  // FT-32, FT-33 and the epic FT-61; FT-34 is blocked but needs Flynn
  await expect(pill('waiting')).toHaveText(/^Blocked or waiting\s*3$/);
  await expect(pill('needs')).toHaveText(/Needs you\s*1$/);
  await pill('waiting').click();
  await expect(page).toHaveURL(/lane=waiting/);
  await expect.poll(() => ids(page)).toEqual(['FT-32', 'FT-33']);
  await expect(page.locator('[data-views-footer]')).toContainText('3 of 7 shown');
  await pill('needs').click();
  await expect.poll(() => ids(page)).toEqual(['FT-34']);
  // with the Blocked filter the pills count blocked tickets only
  await page.goto('/views?kind=task&status=blocked');
  await expect(pill('all')).toHaveText(/All\s*3$/);
  await expect(pill('waiting')).toHaveText(/waiting\s*2$/);
  await expect(pill('needs')).toHaveText(/Needs you\s*1$/);
});

// ---- it follows the links ----

test('adding and removing a "Blocked by" link changes the mark without a reload', async ({ page }) => {
  await open(page, '/i/FT-35');
  const area = itemPage(page);
  await expect(area.getByRole('heading', { level: 1 })).toContainText('Synthetic shelf');
  await page.evaluate(() => ((window as unknown as { same?: boolean }).same = true));
  await expect(page.getByTestId('blocked-by')).toHaveCount(0);
  await area.getByRole('tab', { name: /^Links/ }).click();
  await area.getByTestId('add-link').click();
  const form = area.getByTestId('link-form');
  await pickByEnter(form.getByRole('searchbox'), 'slab');
  await form.getByRole('combobox').selectOption({ label: 'Blocked by' });
  await form.getByRole('button', { name: 'Save link' }).click();
  await expect(page.getByTestId('save-note')).toHaveText('Link added.');
  await expect(area.getByTestId('blocked-by').getByRole('link')).toContainText('FT-31');
  if (wide(page)) await expect(mark(page, 'FT-35')).toHaveText('Blocked by FT-31');
  page.once('dialog', (d) => void d.accept());
  await area.getByRole('button', { name: 'Remove link: Blocked by FT-31', exact: true }).click();
  await expect(page.getByTestId('save-note')).toHaveText('Link removed.');
  await expect(page.getByTestId('blocked-by')).toHaveCount(0);
  if (wide(page)) await expect(mark(page, 'FT-35')).toHaveCount(0);
  expect(await page.evaluate(() => (window as unknown as { same?: boolean }).same)).toBe(true);
});

test('closing the blocker frees the tickets it blocks, and reopening it blocks them again', async ({ page }) => {
  await open(page, '/views?kind=task');
  await expect(mark(page, 'FT-32')).toHaveCount(1);
  await page.evaluate(() => ((window as unknown as { same?: boolean }).same = true));
  await page.locator('[data-ticket="FT-31"]').click();
  const toggle = page.getByTestId('close-toggle');
  for (const [says, marks] of [
    ['Closed.', 0],
    ['Reopened.', 1],
  ] as const) {
    await toggle.click();
    await expect(page.getByTestId('save-note')).toHaveText(says);
    if (!wide(page)) await page.goBack();
    await expect(mark(page, 'FT-32')).toHaveCount(marks);
    await expect(page.locator('[data-group="FT-61"] [data-blocked]')).toHaveCount(marks);
    if (!wide(page)) await page.goForward();
  }
  expect(await page.evaluate(() => (window as unknown as { same?: boolean }).same)).toBe(true);
});

// ---- older copies and servers ----

test('a copy kept by the build before this one is listed again, so the marks come by themselves', async ({ page }) => {
  await open(page);
  await expect(mark(page, 'FT-32')).toHaveCount(1);
  await page.evaluate(
    () =>
      new Promise<void>((resolve, reject) => {
        const req = indexedDB.open('flynn-index');
        req.onerror = () => reject(new Error('no database'));
        req.onsuccess = () => {
          const db = req.result;
          const tx = db.transaction(['rows', 'meta'], 'readwrite');
          const store = tx.objectStore('rows');
          const all = store.getAll();
          all.onsuccess = () => {
            for (const r of all.result as Record<string, unknown>[]) {
              delete r.blocked_by;
              delete r.other_blockers;
              store.put(r);
            }
          };
          // the same epoch and head: only the format says it is old
          tx.objectStore('meta').put({ epoch: 'e1', head: 200, at: Date.now(), format: 4 }, 'marker');
          tx.oncomplete = () => {
            db.close();
            resolve();
          };
          tx.onerror = () => reject(new Error('write failed'));
        };
      }),
  );
  await page.reload();
  await expect(mark(page, 'FT-32')).toHaveText('Blocked by FT-31');
});

test('a server that does not send blockers breaks nothing: no ticket reads as blocked', async ({ page }) => {
  const items = rows();
  const detail = details(items);
  for (const d of Object.values(detail)) Object.assign(d as object, { links: [], blocked_by: undefined, other_blockers: undefined });
  await openShell(page, '/views?kind=task', { items, detail, head: 200 });
  await expect.poll(() => ids(page)).toHaveLength(5);
  await expect(page.locator('[data-blocked]')).toHaveCount(0);
  await page.locator('[data-ticket="FT-32"]').click();
  await expect(itemPage(page).getByRole('heading', { level: 1 })).toContainText(FRAME);
  await expect(page.getByTestId('blocked-by')).toHaveCount(0);
});

// ---- Blocked by in the New ticket form ----

/** The New ticket form, in the pane or the phone's sheet, with a subject typed. */
async function newForm(page: Page) {
  const form = page.locator('[data-new-ticket]');
  await form.getByRole('textbox', { name: /^Subject/ }).fill('Synthetic roof panels');
  const by = form.getByRole('group', { name: 'Blocked by' });
  return { form, by, find: by.getByRole('searchbox', { name: 'Find a ticket that blocks this one' }) };
}

test('a new ticket is made under an epic and blocked by the tickets picked, in one plan', async ({ page }) => {
  const items = [...rows(), row(36, 'task', 'Synthetic old slab', { status: 'done', lane: 'done' }), { ...row(37, 'asset', 'Synthetic slab saw'), id: 'AS-1' }];
  const state = await open(page, '/views?kind=task&new=1', items);
  const { form, by, find } = await newForm(page);
  await form.getByRole('combobox', { name: /^Parent epic/ }).selectOption('FT-60');
  // open tickets only: neither the closed one nor the asset
  await find.fill('slab');
  await expect(by.getByRole('list', { name: 'Matches' }).getByRole('button')).toHaveCount(1);
  // Enter picks the best match and does not send the form
  await page.keyboard.press('Enter');
  await expect(by.locator('[data-blocker]')).toHaveText([/FT-31\s*Synthetic base: pour the slab/]);
  expect(state.commands).toHaveLength(0);
  await expect(find).toBeFocused();
  // what is picked is not offered again; an id finds a ticket too
  await find.fill('slab');
  await expect(by).toContainText('No open ticket on this device matches.');
  for (const id of ['ft-33', 'ft-35']) {
    await find.fill(id);
    await by.getByRole('button', { name: new RegExp(id, 'i') }).click();
  }
  await by.getByRole('button', { name: 'Remove FT-33' }).click();
  await expect(by.locator('[data-blocker]')).toHaveCount(2);
  await form.getByRole('button', { name: 'Create' }).click();
  await expect(page).toHaveURL(/\/i\/FT-62$/);
  expect(state.commands.map((c) => c.mode)).toEqual(['plan', 'apply']);
  expect(planned(state)).toEqual([
    [
      { op: 'create', as: '$new', kind: 'task', parent: 'FT-60', fields: { subject: 'Synthetic roof panels' } },
      { op: 'link', from: 'FT-31', type: 'blocks', to: '$new' },
      { op: 'link', from: 'FT-35', type: 'blocks', to: '$new' },
    ],
  ]);
  // the ticket it opens says so at once
  await expect(itemPage(page).getByTestId('blocked-by').getByRole('link')).toHaveText([/FT-31/, /FT-35/]);
  if (wide(page)) await expect(mark(page, 'FT-62')).toHaveText('Blocked by FT-31, FT-35');
});

test('a picked blocker that was closed meanwhile is explained, nothing is written and the form stays', async ({ page }) => {
  const state = await open(page, '/views?kind=task&new=1');
  const { form, by, find } = await newForm(page);
  for (const id of ['ft-31', 'ft-35']) {
    await pickByEnter(find, id);
  }
  // closed from somewhere else; this device has not heard yet
  Object.assign(state.detail['FT-31'] as object, { closed: { t: T, by: 'flynn' } });
  state.head += 1;
  Object.assign(state.items.find((i) => i.id === 'FT-31')!, { status: 'done', lane: 'done', seq: state.head });
  await form.getByRole('button', { name: 'Create' }).click();
  await expect(form.locator('[data-new-ticket-error]')).toHaveText(
    'FT-31 was closed meanwhile, so nothing is left to wait for there. Nothing was written. Take it off Blocked by, then press Create again.',
  );
  expect(state.commands.map((c) => c.mode)).toEqual(['plan']);
  await expect(form.getByRole('textbox', { name: /^Subject/ })).toHaveValue('Synthetic roof panels');
  await expect(by.locator('[data-blocker="FT-31"]')).toContainText('FT-31 is closed, so it blocks nothing. Remove it.');
  const create = form.getByRole('button', { name: 'Create' });
  await expect(create).toBeDisabled();
  await expect(form.locator('[data-new-ticket-missing]')).toContainText('FT-31 taken off Blocked by');
  await by.getByRole('button', { name: 'Remove FT-31' }).click();
  await create.click();
  await expect(page).toHaveURL(/\/i\/FT-62$/);
  expect(planned(state).at(-1)).toContainEqual({ op: 'link', from: 'FT-35', type: 'blocks', to: '$new' });
});

test('a pick alone counts as unsaved: leaving asks first', async ({ page }) => {
  await open(page, '/views?kind=task&new=1');
  if (!wide(page)) return;
  const form = page.locator('[data-new-ticket]');
  const by = form.getByRole('group', { name: 'Blocked by' });
  await pickByEnter(by.getByRole('searchbox'), 'ft-31');
  await expect(by.locator('[data-blocker="FT-31"]')).toBeVisible();
  let asked = 0;
  page.once('dialog', (d) => {
    asked += 1;
    void d.dismiss();
  });
  await form.locator('[data-new-ticket-cancel]').click();
  await expect(by.locator('[data-blocker="FT-31"]')).toBeVisible();
  expect(asked).toBe(1);
  // with the pick removed there is nothing to lose
  await by.getByRole('button', { name: 'Remove FT-31' }).click();
  await form.locator('[data-new-ticket-cancel]').click();
  await expect(form).toHaveCount(0);
  expect(asked).toBe(1);
});

test('a pick made while the list of items is still on its way waits for the match (FT-1818)', async ({ page }) => {
  const items = rows();
  await mockApi(page, newState({ signedIn: true, items, detail: details(items), head: 200 }));
  let arrive = () => {};
  const held = new Promise<void>((r) => (arrive = r));
  await page.route('**/api/v1/index**', async (r) => {
    await held;
    await r.fallback();
  });
  await page.goto('/views?kind=task&new=1');
  const { by, find } = await newForm(page);
  await find.fill('ft-31');
  await expect(by.getByRole('status')).toHaveText('Getting the list of items');
  setTimeout(arrive, 500);
  await pickByEnter(find, 'ft-31');
  await expect(by.locator('[data-blocker="FT-31"]')).toBeVisible();
});

test('Blocked by has finger-sized controls on a phone, scrolls nothing sideways and passes axe', async ({ page }) => {
  await open(page, '/views?kind=task&new=1');
  const { by, find } = await newForm(page);
  await pickByEnter(find, 'ft-31');
  await find.fill('synthetic');
  await expect(by.getByRole('list', { name: 'Matches' })).toBeVisible();
  if (!wide(page)) {
    for (const b of await by.locator('button, input').all()) expect(Math.round((await b.boundingBox())!.height)).toBeGreaterThanOrEqual(44);
    expect(await find.evaluate((e) => parseFloat(getComputedStyle(e).fontSize))).toBeGreaterThanOrEqual(16);
  }
  expect(await by.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);
  expect((await new AxeBuilder({ page }).include('[data-new-ticket-blocked]').analyze()).violations).toEqual([]);
});
