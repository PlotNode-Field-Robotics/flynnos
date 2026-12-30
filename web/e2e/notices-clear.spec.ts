import type { Page } from '@playwright/test';
import { DRAWER_BELOW, expect, openMenu, test } from './fixtures';
import { mockApi, newState, type MockState } from './mockapi';

// FT-2022: a row is cleared from the list with its ×, or all at once. Nothing
// about the ticket changes and the bell's number still counts it. Synthetic
// data only.

type Obj = Record<string, any>; // eslint-disable-line @typescript-eslint/no-explicit-any

const list = (page: Page) => page.getByRole('region', { name: 'Notifications' });
const row = (page: Page, id: string) => list(page).locator(`[data-notice="item:${id}"]`);
const ROWS = [
  { id: 'FT-960', kind: 'task', title: 'Synthetic lamp', v: 'v:2', ask: 'Plug the lamp in' },
  { id: 'FT-961', kind: 'task', title: 'Synthetic fan', v: 'v:5', ask: 'Plug the fan in' },
];

/** Two waiting items; the mock keeps what `mark_seen` said, as the server does. */
async function start(page: Page) {
  const state: MockState = newState({ signedIn: true });
  (state.home.health as Obj).devices = { worst: null, checked: 0, off: 0, targets: [] };
  state.home.digest = { ...state.home.digest, needs_flynn: { total: 2, rows: ROWS.map((r) => ({ ...r })) } };
  await mockApi(page, state);
  const writes: Obj[] = [];
  await page.route('**/api/v1/command', async (route) => {
    const env = route.request().postDataJSON() as Obj;
    writes.push(env);
    const op = env.ops?.[0];
    if (op?.op !== 'mark_seen') return route.fallback();
    for (const r of (state.home.digest as Obj).needs_flynn.rows) if (op.items[r.id] === r.v) r.cleared = true;
    return route.fulfill({ json: { ok: true, moved: Object.keys(op.items).length } });
  });
  await page.goto('/notes');
  await openList(page);
  return writes;
}

async function openList(page: Page) {
  const nav = await openMenu(page);
  await nav.getByRole('button', { name: /Notifications/ }).click();
  await expect(list(page)).toBeVisible();
}

/** The bell's number, read from the menu. */
async function expectBell(page: Page, n: string) {
  if ((page.viewportSize()?.width ?? 0) < DRAWER_BELOW) {
    await page.goto('/notes');
    await expect((await openMenu(page)).getByTestId('bell-count')).toContainText(n);
    await page.keyboard.press('Escape');
    await openList(page);
  } else await expect(page.getByTestId('bell-count').first()).toContainText(n);
}

test('clear one: only that row goes, no ticket is written and the count stays', async ({ page }) => {
  const writes = await start(page);
  await list(page).getByRole('button', { name: 'Clear notification: FT-960 Synthetic lamp' }).click();
  await expect(row(page, 'FT-960')).toHaveCount(0);
  await expect(row(page, 'FT-961')).toHaveCount(1);
  await expect(list(page)).toContainText('1 cleared from this list, still waiting.');
  await expectBell(page, '2');
  // written once the time for Undo is over, and it is only the seen marker
  await expect.poll(() => writes.length, { timeout: 15_000 }).toBeGreaterThan(0);
  expect(writes.flatMap((w) => w.ops)).toEqual([{ op: 'mark_seen', items: { 'FT-960': 'v:2' } }]);
});

test('clear all, then Undo: everything comes back and nothing is written', async ({ page }) => {
  const writes = await start(page);
  await list(page).getByRole('button', { name: 'Clear all' }).click();
  await expect(row(page, 'FT-960')).toHaveCount(0);
  await expect(row(page, 'FT-961')).toHaveCount(0);
  await list(page).getByRole('button', { name: 'Undo clear' }).click();
  await expect(row(page, 'FT-960')).toHaveCount(1);
  await expect(row(page, 'FT-961')).toHaveCount(1);
  expect(writes).toEqual([]);
});

test('a reload keeps it cleared, and Show cleared still finds it', async ({ page }) => {
  await start(page);
  await list(page).getByRole('button', { name: 'Clear all' }).click();
  await expect(list(page)).toContainText('2 cleared from this list');
  await page.goto('/notes');
  await openList(page);
  await expect(list(page)).toContainText('2 cleared from this list');
  await expect(row(page, 'FT-960')).toHaveCount(0);
  await list(page).getByRole('button', { name: 'Show cleared' }).click();
  await expect(list(page).getByTestId('notices-cleared')).toContainText('FT-960 Synthetic lamp');
});

test('the × works from the keyboard and is big enough to tap', async ({ page }) => {
  await start(page);
  const x = list(page).getByRole('button', { name: 'Clear notification: FT-961 Synthetic fan' });
  const box = await x.boundingBox();
  expect(Math.min(box?.width ?? 0, box?.height ?? 0)).toBeGreaterThanOrEqual(44);
  await x.focus();
  await page.keyboard.press('Enter');
  await expect(row(page, 'FT-961')).toHaveCount(0);
});
