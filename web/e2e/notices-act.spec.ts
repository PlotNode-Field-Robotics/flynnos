import type { Page } from '@playwright/test';
import { expect, openMenu, test } from './fixtures';
import { mockApi, newState, type MockState } from './mockapi';

// FT-2022: the waiting list says what Flynn has to do and lets him act there:
// Done hands it back, Not now puts it off, Undo takes either back, and an
// asked question is answered with a choice. All data is synthetic.

type Obj = Record<string, any>; // eslint-disable-line @typescript-eslint/no-explicit-any

const list = (page: Page) => page.getByRole('region', { name: 'Notifications' });

function waiting(state: MockState, rows: Obj[]) {
  (state.home.health as Obj).devices = { worst: null, checked: 0, off: 0, targets: [] };
  state.home.digest = { ...state.home.digest, needs_flynn: { total: rows.length, rows } };
  for (const r of rows) state.items.push({ id: r.id, kind: r.kind, title: r.title, status: 'waiting', tags: [], updated: 1, v: r.v, seq: 1 });
}

const TASK = { id: 'FT-950', kind: 'task', title: 'Synthetic lamp', v: 'v:3', ask: 'Plug the lamp in', since_ms: Date.now() - 3 * 86_400_000, back: 'todo' };

async function openList(page: Page, state: MockState) {
  await mockApi(page, state);
  await page.goto('/notes');
  const nav = await openMenu(page);
  await nav.getByRole('button', { name: /Notifications/ }).click();
  await expect(list(page)).toBeVisible();
}

const ops = (state: MockState) =>
  (state.commands as Obj[]).filter((c) => c.mode === 'plan').flatMap((c) => c.ops as Obj[]);

test('a row says what to do and how long; Done hands it back and can be undone', async ({ page }) => {
  const state = newState({ signedIn: true });
  waiting(state, [TASK]);
  await openList(page, state);
  await expect(list(page)).toContainText('Plug the lamp in');
  await expect(list(page)).toContainText('waiting 3 days');
  await list(page).getByRole('button', { name: 'Done' }).click();
  await expect(list(page)).toContainText('FT-950 handed back.');
  await expect(list(page).locator('[data-notice="item:FT-950"]')).toHaveCount(0);
  expect(ops(state)).toContainEqual({ op: 'update', id: 'FT-950', expected_version: 'v:3', unset: ['waiting_on'], set: { status: 'todo' } });
  await list(page).getByRole('button', { name: 'Undo FT-950' }).click();
  await expect(list(page).locator('[data-notice="item:FT-950"]')).toHaveCount(1);
  expect(ops(state).some((o) => o.op === 'undo')).toBe(true);
  // an undone tap leaves no note
  expect(ops(state).some((o) => o.op === 'comment')).toBe(false);
});

test('Not now puts it off to a day', async ({ page }) => {
  const state = newState({ signedIn: true });
  waiting(state, [TASK]);
  await openList(page, state);
  await list(page).getByRole('button', { name: 'Not now' }).click();
  await list(page).getByRole('button', { name: 'Tomorrow' }).click();
  await expect(list(page)).toContainText('FT-950 put off to');
  const put = ops(state).find((o) => o.op === 'update');
  expect(put?.set?.start).toMatch(/^\d{4}-\d{2}-\d{2}$/);
  await expect(list(page)).toContainText('Nothing waiting');
});

test('Not now is still gone when the list is read from the server again', async ({ page }) => {
  const state = newState({ signedIn: true });
  waiting(state, [TASK, LAMP2]);
  await openList(page, state);
  // the server's rule (the tickets brief): a ticket put off to a later day is not listed
  let reads = 0;
  await page.route(/\/home\/digest(\?|$)/, (route) => {
    reads += 1;
    const today = new Date().toLocaleDateString('en-CA'); // the day here, as the page counts it
    const off = ops(state).filter((o) => o.op === 'update' && o.set?.start > today).map((o) => o.id);
    const rows = [TASK, LAMP2].filter((r) => !off.includes(r.id));
    return route.fulfill({ json: { ...state.home.digest, needs_flynn: { total: rows.length, rows } } });
  });
  await group(page, 'FT-950').getByRole('button', { name: 'Not now' }).click();
  await list(page).getByRole('button', { name: 'Tomorrow' }).click();
  await expect(list(page)).toContainText('FT-950 put off to');
  await page.reload();
  const nav = await openMenu(page);
  await nav.getByRole('button', { name: /Notifications/ }).click();
  await expect(row(page, 'FT-952')).toBeVisible();
  await expect(row(page, 'FT-950')).toHaveCount(0);
  expect(reads).toBeGreaterThan(0);
});

test('a question has Answer, not Done, also while it is only open', async ({ page }) => {
  const state = newState({ signedIn: true });
  waiting(state, [{ id: 'FT-953', kind: 'question', title: 'Synthetic open question', v: 'v:1' }]);
  await openList(page, state);
  await expect(group(page, 'FT-953').getByRole('button', { name: 'Answer', exact: true })).toBeVisible();
  await expect(list(page).getByRole('button', { name: 'Done' })).toHaveCount(0);
});

test('a refused Undo is not offered again', async ({ page }) => {
  const state = newState({ signedIn: true });
  waiting(state, [TASK]);
  await openList(page, state);
  await group(page, 'FT-950').getByRole('button', { name: 'Done' }).click();
  await expect(list(page)).toContainText('FT-950 handed back.');
  state.planRefuse = { status: 409, error: 'conflict', problems: ['synthetic: it changed'] };
  await list(page).getByRole('button', { name: 'Undo FT-950' }).click();
  await expect(list(page).getByRole('alert')).toContainText('was not undone');
  await expect(list(page).getByRole('button', { name: 'Undo FT-950' })).toHaveCount(0);
});

test('an asked question offers its choices and own words, not Done', async ({ page }) => {
  const state = newState({ signedIn: true });
  waiting(state, [{ id: 'FT-951', kind: 'question', title: 'Synthetic colour?', v: 'v:1', asked: true, choices: ['Red', 'Blue'] }]);
  await openList(page, state);
  await expect(list(page).getByRole('button', { name: 'Done' })).toHaveCount(0);
  await list(page).getByRole('button', { name: 'Answer', exact: true }).click();
  await expect(list(page).getByRole('button', { name: 'Red' })).toBeVisible();
  await expect(list(page).getByRole('textbox', { name: 'Your answer' })).toBeVisible();
});

const LAMP2 = { ...TASK, id: 'FT-952', title: 'Synthetic second lamp', ask: 'Plug the other lamp in' };

const row = (page: Page, id: string) => list(page).locator(`[data-notice="item:${id}"]`);
const group = (page: Page, id: string) => list(page).getByRole('group', { name: `Actions for ${id}` });

test('two rows acted on each keep their own Undo, and it hits its own item', async ({ page }) => {
  const state = newState({ signedIn: true });
  waiting(state, [TASK, LAMP2]);
  await openList(page, state);
  await group(page, 'FT-950').getByRole('button', { name: 'Done' }).click();
  await group(page, 'FT-952').getByRole('button', { name: 'Done' }).click();
  await expect(list(page).getByRole('button', { name: 'Undo FT-950' })).toBeVisible();
  await expect(list(page).getByRole('button', { name: 'Undo FT-952' })).toBeVisible();
  await list(page).getByRole('button', { name: 'Undo FT-950' }).click();
  await expect(list(page).getByRole('button', { name: 'Undo FT-950' })).toHaveCount(0);
  await expect(list(page).getByRole('button', { name: 'Undo FT-952' })).toBeVisible();
  expect(state.items.find((i) => i.id === 'FT-952')?.v).toBe('v:4');
});

test('a double click writes once', async ({ page }) => {
  const state = newState({ signedIn: true });
  waiting(state, [TASK]);
  await openList(page, state);
  await group(page, 'FT-950').getByRole('button', { name: 'Done' }).dblclick();
  await expect(list(page)).toContainText('FT-950 handed back.');
  expect(ops(state).filter((o) => o.op === 'update')).toHaveLength(1);
});

test('an item that changed is said so, read again, and the next try works', async ({ page }) => {
  const state = newState({ signedIn: true });
  waiting(state, [TASK]);
  await openList(page, state);
  await expect(row(page, 'FT-950')).toBeVisible();
  state.items.find((i) => i.id === 'FT-950')!.v = 'v:4';
  state.home.digest = { ...state.home.digest, needs_flynn: { total: 1, rows: [{ ...TASK, v: 'v:4', ask: 'Plug the lamp in the shed' }] } };
  await group(page, 'FT-950').getByRole('button', { name: 'Done' }).click();
  await expect(list(page).getByRole('alert')).toContainText('changed since this list was read');
  await expect(row(page, 'FT-950')).toContainText('Plug the lamp in the shed');
  await group(page, 'FT-950').getByRole('button', { name: 'Done' }).click();
  await expect(list(page)).toContainText('FT-950 handed back.');
});

test('a failed write keeps the row and says why', async ({ page }) => {
  const state = newState({ signedIn: true });
  waiting(state, [TASK]);
  state.planRefuse = { status: 422, error: 'refused', problems: ['synthetic refusal'] };
  await openList(page, state);
  await group(page, 'FT-950').getByRole('button', { name: 'Done' }).click();
  await expect(list(page).getByRole('alert')).toContainText('synthetic refusal');
  await expect(row(page, 'FT-950')).toBeVisible();
  await expect(list(page).getByRole('button', { name: 'Undo FT-950' })).toHaveCount(0);
});

for (const [status, error] of [
  [429, 'rate_limited'],
  [503, 'busy'],
] as const) {
  test(`an Undo the server is too busy for (${status}) is offered again, and then works`, async ({ page }) => {
    const state = newState({ signedIn: true });
    waiting(state, [TASK]);
    await openList(page, state);
    await group(page, 'FT-950').getByRole('button', { name: 'Done' }).click();
    await expect(list(page)).toContainText('FT-950 handed back.');
    state.planRefuse = { status, error };
    const undo = list(page).getByRole('button', { name: 'Undo FT-950' });
    await undo.click();
    await expect(list(page).getByRole('alert')).toContainText('was not undone');
    await expect(undo).toBeVisible();
    expect(ops(state).some((o) => o.op === 'comment')).toBe(false);
    // Done is still in force: the first Undo never got through
    const lands = () => (state.items.find((i) => i.id === 'FT-950') as unknown as Obj).status;
    expect(lands()).toBe('todo');
    state.planRefuse = null;
    await undo.click();
    await expect(undo).toHaveCount(0);
    await expect.poll(lands).not.toBe('todo');
    expect(ops(state).some((o) => o.op === 'comment')).toBe(false);
  });
}
