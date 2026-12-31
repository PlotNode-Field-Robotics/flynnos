import type { Page } from '@playwright/test';
import { DRAWER_BELOW, expect, openMenu, test } from './fixtures';
import { mockApi, newState, type MockState } from './mockapi';

// FT-2022: a row is cleared from the list with its ×, or all at once. Nothing
// about the ticket changes; the number on the bell and in the tab title counts
// only what is not cleared. Synthetic data only.

type Obj = Record<string, any>; // eslint-disable-line @typescript-eslint/no-explicit-any

const list = (page: Page) => page.getByRole('region', { name: 'Notifications' });
const row = (page: Page, id: string) => list(page).locator(`[data-notice="item:${id}"]`);
const ROWS = [
  { id: 'FT-960', kind: 'task', title: 'Synthetic lamp', v: 'v:2', ask: 'Plug the lamp in' },
  { id: 'FT-961', kind: 'task', title: 'Synthetic fan', v: 'v:5', ask: 'Plug the fan in' },
];

/** The health answer the mock was last set up with. */
let healthSeen: Obj = {};

/** Two waiting items; the mock keeps what `mark_seen` said, as the server does. */
async function start(page: Page, targets: Obj[] = []) {
  const state: MockState = newState({ signedIn: true });
  (state.home.health as Obj).devices = { worst: null, checked: targets.length, off: 0, targets };
  healthSeen = state.home.health as Obj;
  state.home.digest = { ...state.home.digest, needs_flynn: { total: 2, rows: ROWS.map((r) => ({ ...r })) } };
  await mockApi(page, state);
  const writes: Obj[] = [];
  await page.route('**/api/v1/command', async (route) => {
    const env = route.request().postDataJSON() as Obj;
    writes.push(env);
    const op = env.ops?.[0];
    if (op?.op !== 'mark_seen') return route.fallback();
    // as the server does: a cleared row is marked and leaves the total
    const needs = (state.home.digest as Obj).needs_flynn;
    for (const r of needs.rows) {
      if (r.cleared || op.items[r.id] !== r.v) continue;
      r.cleared = true;
      needs.total -= 1;
    }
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

/** The number on the bell and in the tab title; 0: neither shows one. */
async function expectNumber(page: Page, n: number) {
  if (n === 0) {
    await expect(page.getByTestId('bell-count')).toHaveCount(0);
    await expect(page).not.toHaveTitle(/^\(/);
    return;
  }
  await expect(page).toHaveTitle(new RegExp(`^\\(${n}\\) `));
  // the drawer's bubble is only there while the menu is open
  if ((page.viewportSize()?.width ?? 0) >= DRAWER_BELOW) await expect(page.getByTestId('bell-count').first()).toContainText(String(n));
}

test('clear one: only that row goes, no ticket is written and the number drops', async ({ page }) => {
  const writes = await start(page);
  await expectNumber(page, 2);
  await list(page).getByRole('button', { name: 'Clear notification: FT-960 Synthetic lamp' }).click();
  await expect(row(page, 'FT-960')).toHaveCount(0);
  await expect(row(page, 'FT-961')).toHaveCount(1);
  await expect(list(page)).toContainText('1 cleared from this list, still waiting.');
  await expectNumber(page, 1);
  // written once the time for Undo is over, and it is only the seen marker
  await expect.poll(() => writes.length, { timeout: 15_000 }).toBeGreaterThan(0);
  expect(writes.flatMap((w) => w.ops)).toEqual([{ op: 'mark_seen', items: { 'FT-960': 'v:2' }, comments: { 'FT-960': 0 } }]);
});

test('clear all, then Undo: everything comes back and nothing is written', async ({ page }) => {
  const writes = await start(page);
  await list(page).getByRole('button', { name: 'Clear all' }).click();
  await expect(row(page, 'FT-960')).toHaveCount(0);
  await expect(row(page, 'FT-961')).toHaveCount(0);
  await expectNumber(page, 0);
  await list(page).getByRole('button', { name: 'Undo clear' }).click();
  await expect(row(page, 'FT-960')).toHaveCount(1);
  await expect(row(page, 'FT-961')).toHaveCount(1);
  await expectNumber(page, 2);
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
  await expectNumber(page, 0);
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

test('a device row cleared here lowers the number here; Home still says it is down', async ({ page }) => {
  await start(page, [{ id: 'dev-a', name: 'Synthetic router', state: 'down', word: 'Down', important: true }]);
  await expectNumber(page, 3);
  await list(page).getByRole('button', { name: 'Clear notification: Synthetic router: Down' }).click();
  await expectNumber(page, 2);
  await page.goto('/');
  await expect(page.getByTestId('the-line')).toContainText('Synthetic router');
  await expectNumber(page, 2);
});

// regression_2022_cleared_trouble_returns: forgotten with the list closed too
test('a cleared device row comes back when the trouble returns with the list closed', async ({ page }) => {
  const down = [{ id: 'dev-a', name: 'Synthetic router', state: 'down', word: 'Down', important: true }];
  let targets: Obj[] = down;
  await start(page, down);
  await page.route('**/api/v1/home/health', (route) => route.fulfill({ json: { ...healthSeen, devices: { worst: null, checked: targets.length, off: 0, targets } } }));
  await expectNumber(page, 3);
  await list(page).getByRole('button', { name: 'Clear notification: Synthetic router: Down' }).click();
  await expectNumber(page, 2);
  targets = [];
  await page.goto('/notes');
  await expect.poll(() => page.evaluate(() => localStorage.getItem('flynnos.cleared') ?? '')).not.toContain('device:dev-a');
  targets = down;
  await page.goto('/notes');
  await expectNumber(page, 3);
});
