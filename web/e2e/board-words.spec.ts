import { expect, openShell, test } from './fixtures';
import type { MockItem } from './mockapi';

test('Board: a status with no column of its own is written as a word', async ({ page }) => {
  const item: MockItem = { id: 'FT-35', kind: 'task', title: 'Epsilon synthetic task', status: 'review', tags: [], updated: 1_760_000_000_000, v: 'v:1', seq: 35 };
  await openShell(page, '/views?kind=task&layout=board', { items: [item], head: 40 });
  await expect(page.getByRole('combobox', { name: 'Move FT-35 to' }).locator('option').first()).toHaveText('Review');
});
