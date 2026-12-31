import { expect, openShell, test } from './fixtures';
import type { MockItem } from './mockapi';

test('on a laptop the Due column is on screen with long names (FT-2010)', async ({ page }) => {
  await page.setViewportSize({ width: 1400, height: 800 });
  const long = 'synthetic words that go on and on '.repeat(3);
  const epic: MockItem = { id: 'FT-10', kind: 'epic', title: long, status: 'todo', tags: [], updated: 1_760_000_000_000, v: 'v:1', seq: 10 };
  const task: MockItem = { ...epic, id: 'FT-31', kind: 'task', parent: 'FT-10', area_label: long, category_label: long, created_by: long, due: '2026-01-05', priority: 'high', seq: 31 };
  await openShell(page, '/views?kind=task&layout=table', { items: [epic, task], head: 40 });
  const table = page.getByRole('table', { name: 'Tickets, table' });
  await expect(table.getByRole('columnheader', { name: 'Due' })).toBeInViewport({ ratio: 1 });
});
