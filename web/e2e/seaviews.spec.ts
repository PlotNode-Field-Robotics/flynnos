import { expect, openShell, test } from './fixtures';
import { newRegistry, type MockItem } from './mockapi';

// Portal stage 5, Sea views (FT-273): the board, smart filters, saved views
// and bulk edit with a preview. The server is the mock in mockapi.ts; every
// row is synthetic. The Rust route tests cover the real /smart and /command.

const T0 = 1_760_000_000_000;

const task = (n: number, status: string, v = 'v:1'): MockItem => ({
  id: `FT-${n}`,
  kind: 'task',
  title: `Synthetic task number ${n}`,
  status,
  tags: [],
  updated: T0 + n * 1000,
  v,
  seq: n + 2,
});

const items = (): MockItem[] => [task(1, 'open', 'v:2'), task(2, 'doing'), task(3, 'open'), task(4, 'done')];

const lane = (page: import('@playwright/test').Page, name: string) => page.locator(`[data-lane="${name}"]`);
const ids = (page: import('@playwright/test').Page) => page.locator('[data-row] [data-col="id"]').allTextContents();

// ---- the board ----

test('the board has a column per status in the registry, and each card sits in its own', async ({ page }) => {
  await openShell(page, '/views?kind=task&view=board', { items: items(), head: 10 });
  await expect(page.getByRole('group', { name: 'Tasks, board' })).toBeVisible();
  await expect(page.locator('[data-lane]')).toHaveCount(3);
  expect(await page.locator('[data-lane]').evaluateAll((els) => els.map((e) => e.getAttribute('data-lane')))).toEqual(['open', 'doing', 'done']);
  await expect(lane(page, 'open').locator('[data-card]')).toHaveCount(2);
  await expect(lane(page, 'doing').locator('[data-card="FT-2"]')).toBeVisible();
  await expect(lane(page, 'done').locator('[data-card="FT-4"]')).toBeVisible();
  // the layout button says it is the one on
  await expect(page.getByRole('group', { name: 'Layout' }).getByRole('button', { name: 'Board' })).toHaveAttribute('aria-pressed', 'true');
  await expect(page).toHaveURL(/view=board/);
});

test('a kind with no status list has no board', async ({ page }) => {
  await openShell(page, '/views?kind=article');
  await expect(page.getByRole('group', { name: 'Layout' })).toHaveCount(0);
  await expect(page.locator('[data-board]')).toHaveCount(0);
});

test('moving a card plans, then applies, and the card ends up in the new column', async ({ page }) => {
  const state = await openShell(page, '/views?kind=task&view=board', { items: items(), head: 10 });
  await expect(lane(page, 'open').locator('[data-card="FT-1"]')).toBeVisible();
  await page.getByRole('combobox', { name: 'Move FT-1 to' }).selectOption('doing');
  await expect(lane(page, 'doing').locator('[data-card="FT-1"]')).toBeVisible();
  await expect(lane(page, 'open').locator('[data-card="FT-1"]')).toHaveCount(0);
  // the write went through the command route as a plan, then an apply of that plan
  expect(state.commands.map((c) => c.mode)).toEqual(['plan', 'apply']);
  expect(state.commands[0]!.ops).toEqual([{ op: 'update', id: 'FT-1', set: { status: 'doing' }, expected_version: 'v:2' }]);
  expect(state.commands[1]!.plan_id).toBe('pl-1');
  expect(state.items.find((i) => i.id === 'FT-1')!.status).toBe('doing');
});

test('a move the server refuses says so and the card stays where it was', async ({ page }) => {
  const state = await openShell(page, '/views?kind=task&view=board', { items: items(), head: 10 });
  state.planRefuse = { status: 409, error: 'conflict' };
  page.once('dialog', (d) => void d.accept());
  await page.getByRole('combobox', { name: 'Move FT-3 to' }).selectOption('done');
  await expect(page.locator('[data-move-error]')).toContainText('Nothing was written');
  await expect(lane(page, 'open').locator('[data-card="FT-3"]')).toBeVisible();
  // no apply was sent for a plan that was refused
  expect(state.commands.map((c) => c.mode)).toEqual(['plan']);
});

// ---- bulk edit ----

const pick = (page: import('@playwright/test').Page, id: string) => page.getByRole('checkbox', { name: `Pick ${id}` });

test('picked rows are edited together: preview first, then apply as one change, then undo', async ({ page }) => {
  const state = await openShell(page, '/views?kind=task&view=table', { items: items(), head: 10 });
  await expect.poll(() => ids(page)).toEqual(['FT-4', 'FT-3', 'FT-2', 'FT-1']);
  // nothing picked: no bar
  await expect(page.locator('[data-bulk]')).toHaveCount(0);
  await pick(page, 'FT-1').check();
  await pick(page, 'FT-3').check();
  await expect(page.locator('[data-bulk-count]')).toHaveText('2 picked');
  const bar = page.getByRole('group', { name: 'Edit the picked rows' });
  await bar.getByRole('combobox', { name: 'Field' }).selectOption('status');
  await bar.getByRole('combobox', { name: 'Set to' }).selectOption('doing');
  await bar.getByRole('button', { name: 'Preview changes' }).click();

  // the preview is the server's dry run: nothing is written yet
  const dlg = page.getByRole('dialog', { name: 'Preview of the change' });
  await expect(dlg).toBeVisible();
  await expect(dlg.locator('[data-preview-row="FT-1"]')).toContainText('status: open → doing');
  await expect(dlg.locator('[data-preview-row="FT-3"]')).toContainText('status: open → doing');
  await expect(dlg.locator('[data-bulk-summary]')).toContainText('2 items');
  expect(state.commands.map((c) => c.mode)).toEqual(['plan']);
  expect(state.items.filter((i) => i.status === 'doing').map((i) => i.id)).toEqual(['FT-2']);

  // apply: one apply of that plan, one receipt
  await dlg.getByRole('button', { name: 'Apply to 2 items' }).click();
  await expect(page.locator('[data-bulk-done]')).toContainText('Applied to 2 items as one change (rc-1)');
  expect(state.commands.map((c) => c.mode)).toEqual(['plan', 'apply']);
  expect(state.commands[1]!.plan_id).toBe('pl-1');
  const ops = state.commands[0]!.ops as { id: string; set: unknown; expected_version: string }[];
  expect(ops.map((o) => [o.id, o.expected_version])).toEqual([
    ['FT-1', 'v:2'],
    ['FT-3', 'v:1'],
  ]);
  await expect(page.locator('[data-bulk]')).toHaveCount(0);
  await expect(page.locator('[data-row]', { hasText: 'FT-1' }).locator('.pill')).toHaveText('doing');
  await expect(page.locator('[data-row]', { hasText: 'FT-3' }).locator('.pill')).toHaveText('doing');

  // undo takes the receipt back (planned and applied like any write)
  await page.locator('[data-bulk-done]').getByRole('button', { name: 'Undo' }).click();
  await expect(page.locator('[data-bulk-done]')).toContainText('Undone (rc-1)');
  expect(state.commands.map((c) => c.mode)).toEqual(['plan', 'apply', 'plan', 'apply']);
  expect(state.commands[2]!.ops).toEqual([{ op: 'undo', receipt: 'rc-1' }]);
  await expect(page.locator('[data-row]', { hasText: 'FT-1' }).locator('.pill')).toHaveText('open');
  await expect(page.locator('[data-row]', { hasText: 'FT-3' }).locator('.pill')).toHaveText('open');
});

test('cancelling the preview writes nothing', async ({ page }) => {
  const state = await openShell(page, '/views?kind=task&view=table', { items: items(), head: 10 });
  await pick(page, 'FT-1').check();
  const bar = page.getByRole('group', { name: 'Edit the picked rows' });
  await bar.getByRole('combobox', { name: 'Field' }).selectOption('status');
  await bar.getByRole('combobox', { name: 'Set to' }).selectOption('done');
  await bar.getByRole('button', { name: 'Preview changes' }).click();
  const dlg = page.getByRole('dialog', { name: 'Preview of the change' });
  await expect(dlg).toBeVisible();
  await dlg.getByRole('button', { name: 'Cancel' }).click();
  await expect(dlg).toBeHidden();
  expect(state.commands.map((c) => c.mode)).toEqual(['plan']);
  expect(state.items.find((i) => i.id === 'FT-1')!.status).toBe('open');
});

test('rows that already have the value are left out of the preview', async ({ page }) => {
  const state = await openShell(page, '/views?kind=task&view=table', { items: items(), head: 10 });
  await pick(page, 'FT-1').check();
  await pick(page, 'FT-2').check();
  const bar = page.getByRole('group', { name: 'Edit the picked rows' });
  await bar.getByRole('combobox', { name: 'Field' }).selectOption('status');
  await bar.getByRole('combobox', { name: 'Set to' }).selectOption('doing');
  await bar.getByRole('button', { name: 'Preview changes' }).click();
  const dlg = page.getByRole('dialog', { name: 'Preview of the change' });
  await expect(dlg.locator('[data-preview-row]')).toHaveCount(1);
  await expect(dlg).toContainText('1 already has this value');
  expect((state.commands[0]!.ops as unknown[]).length).toBe(1);
});

test('a stale pick is refused by the server and nothing is written', async ({ page }) => {
  const state = await openShell(page, '/views?kind=task&view=table', { items: items(), head: 10 });
  state.planRefuse = { status: 409, error: 'conflict' };
  await pick(page, 'FT-1').check();
  const bar = page.getByRole('group', { name: 'Edit the picked rows' });
  await bar.getByRole('combobox', { name: 'Field' }).selectOption('status');
  await bar.getByRole('combobox', { name: 'Set to' }).selectOption('done');
  await bar.getByRole('button', { name: 'Preview changes' }).click();
  await expect(page.locator('[data-bulk-error]')).toContainText('Nothing was written');
  await expect(page.getByRole('dialog', { name: 'Preview of the change' })).toBeHidden();
  expect(state.commands.map((c) => c.mode)).toEqual(['plan']);
});

test('the preview is pinned to the version the page read: a row changed since is refused', async ({ page }) => {
  const state = await openShell(page, '/views?kind=task&view=table', { items: items(), head: 10 });
  await pick(page, 'FT-1').check();
  const bar = page.getByRole('group', { name: 'Edit the picked rows' });
  await bar.getByRole('combobox', { name: 'Field' }).selectOption('status');
  await bar.getByRole('combobox', { name: 'Set to' }).selectOption('done');
  // someone else changes FT-1 after the pick and before the preview; the page has not heard yet
  state.items.find((i) => i.id === 'FT-1')!.v = 'v:3';
  await bar.getByRole('button', { name: 'Preview changes' }).click();
  await expect(page.locator('[data-bulk-error]')).toContainText('Nothing was written');
  // the plan carried the version the page read, not the newer one
  expect((state.commands[0]!.ops as { expected_version: string }[])[0]!.expected_version).toBe('v:2');
  expect(state.commands.map((c) => c.mode)).toEqual(['plan']);
  expect(state.items.find((i) => i.id === 'FT-1')!.status).toBe('open');
});

test('a row with no version is not edited and is listed as such', async ({ page }) => {
  const state = await openShell(page, '/views?kind=task&view=table', {
    items: [{ ...task(1, 'open'), v: '' }, task(3, 'open')],
    head: 10,
  });
  await pick(page, 'FT-1').check();
  await pick(page, 'FT-3').check();
  const bar = page.getByRole('group', { name: 'Edit the picked rows' });
  await expect(bar.locator('[data-bulk-noversion]')).toContainText("Can't edit (no version): FT-1");
  await bar.getByRole('combobox', { name: 'Field' }).selectOption('status');
  await bar.getByRole('combobox', { name: 'Set to' }).selectOption('done');
  await bar.getByRole('button', { name: 'Preview changes' }).click();
  // the click only starts the request: wait for the server to have been asked
  await expect.poll(() => state.commands.length).toBeGreaterThan(0);
  const ops = state.commands[0]!.ops as { id: string; expected_version?: string }[];
  expect(ops.map((o) => [o.id, o.expected_version])).toEqual([['FT-3', 'v:1']]);
});

test('pick all picks the shown rows, and clear picks empties the bar', async ({ page }) => {
  await openShell(page, '/views?kind=task&view=table&status=open', { items: items(), head: 10 });
  await expect.poll(() => ids(page)).toEqual(['FT-3', 'FT-1']);
  await page.getByRole('checkbox', { name: 'Pick all shown rows' }).check();
  await expect(page.locator('[data-bulk-count]')).toHaveText('2 picked');
  await page.getByRole('button', { name: 'Clear picks' }).click();
  await expect(page.locator('[data-bulk]')).toHaveCount(0);
});

// ---- finished statuses close and reopen (FT-1940) ----

test('a finished status closes tickets and an open one reopens them', async ({ page }) => {
  const state = await openShell(page, '/views?kind=task&view=board', { items: [task(1, 'open'), task(3, 'open')], head: 10 });
  // a cancelled confirm writes nothing
  page.once('dialog', (d) => void d.dismiss());
  await page.getByRole('combobox', { name: 'Move FT-1 to' }).selectOption('done');
  await expect(page.getByRole('combobox', { name: 'Move FT-1 to' })).toHaveValue('open');
  expect(state.commands).toEqual([]);

  await page.getByRole('group', { name: 'Layout' }).getByRole('button', { name: 'Table' }).click();
  await pick(page, 'FT-1').check();
  await pick(page, 'FT-3').check();
  const bar = page.getByRole('group', { name: 'Edit the picked rows' });
  await bar.getByRole('combobox', { name: 'Field' }).selectOption('status');
  await bar.getByRole('combobox', { name: 'Set to' }).selectOption('done');
  await bar.getByRole('button', { name: 'Preview changes' }).click();
  const dlg = page.getByRole('dialog', { name: 'Preview of the change' });
  await expect(dlg.locator('[data-bulk-summary]')).toContainText('Close 2 tickets as done.');
  await dlg.getByRole('button', { name: 'Apply to 2 items' }).click();
  await expect(page.locator('[data-bulk-done]')).toContainText('Applied to 2 items');
  expect(state.commands[0]!.ops).toEqual([
    { op: 'close', id: 'FT-1', status: 'done', expected_version: 'v:1' },
    { op: 'close', id: 'FT-3', status: 'done', expected_version: 'v:1' },
  ]);

  await pick(page, 'FT-1').check();
  await bar.getByRole('combobox', { name: 'Field' }).selectOption('status');
  await bar.getByRole('combobox', { name: 'Set to' }).selectOption('open');
  await bar.getByRole('button', { name: 'Preview changes' }).click();
  await expect(dlg.locator('[data-bulk-summary]')).toContainText('Reopen 1 ticket as open.');
});

test('after a bulk close the next preview waits for the rows to be read again', async ({ page }) => {
  const state = await openShell(page, '/views?kind=task&view=table', { items: [task(1, 'open')], head: 10 });
  const bar = page.getByRole('group', { name: 'Edit the picked rows' });
  const dlg = page.getByRole('dialog', { name: 'Preview of the change' });
  const choose = async (status: string) => {
    await pick(page, 'FT-1').check();
    await bar.getByRole('combobox', { name: 'Field' }).selectOption('status');
    await bar.getByRole('combobox', { name: 'Set to' }).selectOption(status);
  };
  await choose('done');
  await bar.getByRole('button', { name: 'Preview changes' }).click();
  let release = () => {};
  state.indexGate = new Promise<void>((r) => (release = r));
  await dlg.getByRole('button', { name: 'Apply to 1 item' }).click();
  await expect(page.locator('[data-bulk-done]')).toContainText('Applied to 1 item');
  await choose('doing');
  await expect(bar.locator('[data-bulk-refreshing]')).toBeVisible();
  await expect(bar.getByRole('button', { name: 'Preview changes' })).toBeDisabled();
  state.indexGate = null;
  release();
  await bar.getByRole('button', { name: 'Preview changes' }).click();
  await expect(dlg.locator('[data-bulk-summary]')).toContainText('Reopen 1 ticket as doing.');
});

test('the preview has one line per ticket, with the status change of a close and of a reopen and close', async ({ page }) => {
  const registry = newRegistry();
  registry.kinds.find((k) => k.name === 'task')!.fields.find((f) => f.name === 'status')!.options = ['open', 'done', 'canceled'];
  await openShell(page, '/views?kind=task&view=table', { registry, items: [task(1, 'open'), task(4, 'done')], head: 10 });
  await pick(page, 'FT-1').check();
  await pick(page, 'FT-4').check();
  const bar = page.getByRole('group', { name: 'Edit the picked rows' });
  await bar.getByRole('combobox', { name: 'Field' }).selectOption('status');
  await bar.getByRole('combobox', { name: 'Set to' }).selectOption('canceled');
  await bar.getByRole('button', { name: 'Preview changes' }).click();
  const dlg = page.getByRole('dialog', { name: 'Preview of the change' });
  await expect(dlg.locator('[data-preview-row]')).toHaveCount(2);
  await expect(dlg.locator('[data-preview-row="FT-1"]')).toContainText('status: open → canceled');
  await expect(dlg.locator('[data-preview-row="FT-4"]')).toContainText('status: done → canceled');
});

test('a question with no answer is left out of a bulk close and named', async ({ page }) => {
  const registry = newRegistry();
  const base = registry.kinds.find((k) => k.name === 'task')!;
  registry.kinds.push({ ...base, name: 'question', label: 'Questions', singular: 'question', fields: [{ name: 'status', type: 'select', required: false, options: ['open', 'asked', 'answered', 'dropped'] }] });
  const question = (n: number, status: string): MockItem => ({ ...task(n, status), kind: 'question' });
  const state = await openShell(page, '/views?kind=question&view=table', { registry, items: [question(8, 'open'), question(9, 'asked')], head: 10 });
  await pick(page, 'FT-8').check();
  await pick(page, 'FT-9').check();
  const bar = page.getByRole('group', { name: 'Edit the picked rows' });
  await bar.getByRole('combobox', { name: 'Field' }).selectOption('status');
  await bar.getByRole('combobox', { name: 'Set to' }).selectOption('dropped');
  await expect(bar.locator('[data-bulk-questions]')).toContainText('FT-8, FT-9');
  await expect(bar.getByRole('button', { name: 'Preview changes' })).toBeDisabled();
  expect(state.commands).toEqual([]);
});

test('done to canceled reopens and closes again in one plan', async ({ page }) => {
  const registry = newRegistry();
  registry.kinds.find((k) => k.name === 'task')!.fields.find((f) => f.name === 'status')!.options = ['open', 'done', 'canceled'];
  const state = await openShell(page, '/views?kind=task&view=board', { registry, items: [task(4, 'done')], head: 10 });
  page.once('dialog', (d) => void d.accept());
  await page.getByRole('combobox', { name: 'Move FT-4 to' }).selectOption('canceled');
  await expect(lane(page, 'canceled').locator('[data-card="FT-4"]')).toBeVisible();
  expect(state.commands[0]!.ops).toEqual([
    { op: 'reopen', id: 'FT-4', expected_version: 'v:1' },
    { op: 'close', status: 'canceled', id: 'FT-4', expected_version: 'v:1' },
  ]);
});

// ---- smart filters ----

const SMART = [
  { id: 'blocked-on-me', label: 'Blocked on me' },
  { id: 'due-this-week', label: 'Due this week' },
  { id: 'recent-decisions', label: 'Recent decisions' },
  { id: 'shop-and-fleet', label: 'Shop & fleet' },
];

const smartState = () => ({
  filters: SMART,
  runs: {
    'blocked-on-me': [task(11, 'waiting')],
    'due-this-week': [task(12, 'open'), task(13, 'doing')],
    'recent-decisions': [{ id: 'F-9', kind: 'decision', title: 'Synthetic decision nine', status: 'decided', tags: [], updated: T0, v: 'v:1', seq: 30 }],
    'shop-and-fleet': [{ id: 'FT-14', kind: 'task', title: 'Synthetic truck job', status: 'todo', tags: ['truck'], updated: T0, v: 'v:1', seq: 31 }],
  } as Record<string, MockItem[]>,
  truncated: {},
});

for (const [id, label, shown] of [
  ['blocked-on-me', 'Blocked on me', ['FT-11']],
  ['due-this-week', 'Due this week', ['FT-13', 'FT-12']],
  ['recent-decisions', 'Recent decisions', ['F-9']],
  ['shop-and-fleet', 'Shop & fleet', ['FT-14']],
] as const) {
  test(`the smart filter "${label}" shows what the server answers for it`, async ({ page }) => {
    const state = await openShell(page, '/views', { items: items(), head: 10, smart: smartState() });
    const chips = page.getByRole('group', { name: 'Smart filters' });
    await expect(chips.getByRole('button')).toHaveText(SMART.map((s) => s.label));
    await chips.getByRole('button', { name: label, exact: true }).click();
    await expect(chips.getByRole('button', { name: label, exact: true })).toHaveAttribute('aria-pressed', 'true');
    await expect.poll(() => ids(page)).toEqual([...shown]);
    expect(state.calls).toContain(`GET /smart/${id}`);
    await expect(page.locator('[data-smart-note]')).toContainText(`${label}: ${shown.length} ${shown.length === 1 ? 'match' : 'matches'}`);
    await expect(page).toHaveURL(new RegExp(`smart=${id}`));
    // the rows are the index's own columns, across kinds: a kind column, no kind picker
    await expect(page.getByRole('columnheader', { name: /Kind/ })).toBeVisible();
    await expect(page.getByRole('combobox', { name: 'Kind' })).toHaveCount(0);
    // pressing it again turns it off and the kind view is back
    await chips.getByRole('button', { name: label, exact: true }).click();
    await expect(page.getByRole('combobox', { name: 'Kind' })).toBeVisible();
  });
}

test('a smart filter in the address comes back after a reload', async ({ page }) => {
  await openShell(page, '/views?smart=due-this-week', { items: items(), head: 10, smart: smartState() });
  await expect.poll(() => ids(page)).toEqual(['FT-13', 'FT-12']);
  await expect(page.getByRole('button', { name: 'Due this week' })).toHaveAttribute('aria-pressed', 'true');
});

test('a smart filter the server does not have says so, and shows no rows', async ({ page }) => {
  await openShell(page, '/views?smart=no-such-filter', { items: items(), head: 10, smart: smartState() });
  await expect(page.getByText('Could not run this filter')).toBeVisible();
  await expect(page.locator('[data-row]')).toHaveCount(0);
});

test('with no smart filters from the server none are offered', async ({ page }) => {
  await openShell(page, '/views', { items: items(), head: 10, smartFail: 501 });
  await expect(page.getByRole('combobox', { name: 'Kind' })).toBeVisible();
  await expect(page.getByRole('group', { name: 'Smart filters' })).toHaveCount(0);
});

test('rows of different kinds cannot be edited together', async ({ page }) => {
  await openShell(page, '/views?smart=due-this-week', {
    items: items(),
    head: 10,
    smart: {
      ...smartState(),
      runs: { 'due-this-week': [task(12, 'open'), { id: 'F-9', kind: 'decision', title: 'Synthetic decision nine', status: 'decided', tags: [], updated: T0, v: 'v:1', seq: 30 }] },
    },
  });
  await expect.poll(() => ids(page)).toEqual(['FT-12', 'F-9']);
  await pick(page, 'FT-12').check();
  await pick(page, 'F-9').check();
  await expect(page.locator('[data-bulk]')).toContainText('Pick rows of one kind');
  await expect(page.getByRole('button', { name: 'Preview changes' })).toHaveCount(0);
});

// ---- saved views ----

test('a view is saved under a name, kept on this device, and puts the choices back', async ({ page }) => {
  await openShell(page, '/views?kind=task&view=table', { items: items(), head: 10 });
  await expect.poll(() => ids(page)).toEqual(['FT-4', 'FT-3', 'FT-2', 'FT-1']);
  await page.getByRole('combobox', { name: 'Status' }).selectOption('open');
  await page.getByRole('group', { name: 'Layout' }).getByRole('button', { name: 'List' }).click();
  await page.getByRole('button', { name: 'Save this view' }).click();
  await page.getByRole('textbox', { name: 'Name for this view' }).fill('Open tasks');
  await page.getByRole('button', { name: 'Save', exact: true }).click();
  const saved = page.getByRole('group', { name: 'Saved views' });
  await expect(saved.getByRole('button', { name: 'Open tasks', exact: true })).toBeVisible();
  await expect(saved).toContainText('Saved on this device only');

  // change the screen, then open the saved view
  await page.getByRole('combobox', { name: 'Status' }).selectOption('');
  await page.getByRole('group', { name: 'Layout' }).getByRole('button', { name: 'Table' }).click();
  await expect.poll(() => ids(page)).toEqual(['FT-4', 'FT-3', 'FT-2', 'FT-1']);
  await saved.getByRole('button', { name: 'Open tasks', exact: true }).click();
  await expect(page.getByRole('combobox', { name: 'Status' })).toHaveValue('open');
  await expect(page.getByRole('list', { name: 'Tasks, list' }).getByRole('listitem')).toHaveCount(2);

  // it is still there after a reload, then it can be removed
  await page.reload();
  await expect(saved.getByRole('button', { name: 'Open tasks', exact: true })).toBeVisible();
  await saved.getByRole('button', { name: 'Remove the saved view Open tasks' }).click();
  await expect(saved.getByRole('button', { name: 'Open tasks', exact: true })).toHaveCount(0);
});

test('a smart filter can be saved too', async ({ page }) => {
  await openShell(page, '/views?smart=due-this-week', { items: items(), head: 10, smart: smartState() });
  await expect.poll(() => ids(page)).toEqual(['FT-13', 'FT-12']);
  await page.getByRole('button', { name: 'Save this view' }).click();
  await page.getByRole('textbox', { name: 'Name for this view' }).fill('This week');
  await page.getByRole('button', { name: 'Save', exact: true }).click();
  await page.getByRole('button', { name: 'Due this week' }).click();
  await expect(page.getByRole('combobox', { name: 'Kind' })).toBeVisible();
  await page.getByRole('button', { name: 'This week', exact: true }).click();
  await expect.poll(() => ids(page)).toEqual(['FT-13', 'FT-12']);
});

// ---- touch ----

test('the new controls are at least 44 px', async ({ page }) => {
  await openShell(page, '/views?kind=task&view=table', { items: items(), head: 10, smart: smartState() });
  await expect.poll(() => ids(page)).toEqual(['FT-4', 'FT-3', 'FT-2', 'FT-1']);
  await pick(page, 'FT-1').check();
  const sizes = async (selector: string) =>
    page.locator(selector).evaluateAll((els) => els.map((e) => [e.getAttribute('aria-label') ?? e.textContent ?? '', e.getBoundingClientRect().height, e.getBoundingClientRect().width] as const));
  const all = [
    ...(await sizes('main [data-smart] button')),
    ...(await sizes('main [data-saved] button')),
    ...(await sizes('main [data-bulk] button, main [data-bulk] select')),
    ...(await sizes('main .pick')),
  ];
  expect(all.length).toBeGreaterThan(10);
  for (const [name, h, w] of all) {
    expect(h, name).toBeGreaterThanOrEqual(43.5);
    expect(w, name).toBeGreaterThanOrEqual(43.5);
  }
  // and on the board: the cards' title links and their move lists
  await page.getByRole('group', { name: 'Layout' }).getByRole('button', { name: 'Board' }).click();
  const board = [...(await sizes('main [data-card] a')), ...(await sizes('main [data-card] select'))];
  expect(board.length).toBe(8);
  for (const [name, h] of board) expect(h, name).toBeGreaterThanOrEqual(43.5);
});

test('a bulk edit whose answer was a 502 keeps its preview, and applying again writes once', async ({ page }) => {
  const state = await openShell(page, '/views?kind=task&view=table', { items: items(), head: 10, loseAnswerAs: 502 });
  state.loseAnswer.add('close');
  await pick(page, 'FT-1').check();
  const bar = page.getByRole('group', { name: 'Edit the picked rows' });
  await bar.getByRole('combobox', { name: 'Field' }).selectOption('status');
  await bar.getByRole('combobox', { name: 'Set to' }).selectOption('done');
  await bar.getByRole('button', { name: 'Preview changes' }).click();
  const dlg = page.getByRole('dialog', { name: 'Preview of the change' });
  await dlg.getByRole('button', { name: 'Apply to 1 item' }).click();
  await expect(dlg.getByRole('alert')).toContainText('it is not known whether this was saved');
  await expect(dlg).not.toContainText('Nothing was written.');
  await dlg.getByRole('button', { name: 'Apply to 1 item' }).click();
  await expect(page.locator('[data-bulk-done]')).toContainText('rc-1');
  const applies = state.commands.filter((c) => c.mode === 'apply');
  expect(applies).toHaveLength(2);
  expect(applies[1]).toEqual(applies[0]);
});
