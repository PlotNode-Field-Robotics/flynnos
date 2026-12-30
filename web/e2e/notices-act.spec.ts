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
  await list(page).getByRole('button', { name: 'Undo' }).click();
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

test('an asked question offers its choices and own words, not Done', async ({ page }) => {
  const state = newState({ signedIn: true });
  waiting(state, [{ id: 'FT-951', kind: 'question', title: 'Synthetic colour?', v: 'v:1', asked: true, choices: ['Red', 'Blue'] }]);
  await openList(page, state);
  await expect(list(page).getByRole('button', { name: 'Done' })).toHaveCount(0);
  await list(page).getByRole('button', { name: 'Answer', exact: true }).click();
  await expect(list(page).getByRole('button', { name: 'Red' })).toBeVisible();
  await expect(list(page).getByRole('textbox', { name: 'Your answer' })).toBeVisible();
});
