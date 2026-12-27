import { expect, openShell, test } from './fixtures';
import type { MockItem } from './mockapi';

// Portal stage 5: dragging a board card to another column (a pointer extra;
// the same move is on every card's "Move to" list, tested in seaviews.spec.ts).
// Chromium only (the file name says so): it is the browser whose drag events
// the test driver sends faithfully. Synthetic rows.

const T0 = 1_760_000_000_000;
const rows: MockItem[] = [
  { id: 'FT-1', kind: 'task', title: 'Synthetic drag one', status: 'open', tags: [], updated: T0, v: 'v:1', seq: 3 },
  { id: 'FT-2', kind: 'task', title: 'Synthetic drag two', status: 'doing', tags: [], updated: T0 + 1000, v: 'v:1', seq: 4 },
];

test('dragging a card into a column plans and applies the move', async ({ page }) => {
  const state = await openShell(page, '/views?kind=task&view=board', { items: rows, head: 10 });
  await expect(page.locator('[data-lane="open"] [data-card="FT-1"]')).toBeVisible();
  page.once('dialog', (d) => {
    expect(d.message()).toBe('Close 1 ticket (FT-1) as done?');
    void d.accept();
  });
  await page.locator('[data-card="FT-1"]').dragTo(page.locator('[data-lane="done"]'));
  await expect(page.locator('[data-lane="done"] [data-card="FT-1"]')).toBeVisible();
  expect(state.commands.map((c) => c.mode)).toEqual(['plan', 'apply']);
  expect(state.commands[0]!.ops).toEqual([{ op: 'close', id: 'FT-1', status: 'done', expected_version: 'v:1' }]);
});

test('dropping a card on its own column does nothing', async ({ page }) => {
  const state = await openShell(page, '/views?kind=task&view=board', { items: rows, head: 10 });
  await page.locator('[data-card="FT-2"]').dragTo(page.locator('[data-lane="doing"]'));
  await expect(page.locator('[data-lane="doing"] [data-card="FT-2"]')).toBeVisible();
  expect(state.commands).toEqual([]);
});
