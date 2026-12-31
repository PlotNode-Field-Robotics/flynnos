import { expect, openShell, test } from './fixtures';
import type { MockItem } from './mockapi';

// What is put off leaves Needs you until its wait ends. The server's lane has
// no clock, so the page reads the dates. Every row is synthetic.

const T = 1_760_000_000_000;
const row = (n: number, title: string, over: Partial<MockItem> = {}): MockItem => ({
  id: `FT-${n}`,
  kind: 'task',
  title,
  status: 'waiting',
  tags: [],
  updated: T + n * 1000,
  v: 'v:4',
  seq: n,
  lane: 'needs_flynn',
  needs_you: true,
  category: 'home',
  ...over,
});

test('a put-off ticket is not under Needs you, one whose wait has ended is', async ({ page }) => {
  const items = [
    row(71, 'Synthetic put off to later', { start: '2999-01-01' }),
    row(72, 'Synthetic due far ahead', { due: '2999-01-01' }),
    row(73, 'Synthetic wait ended', { start: '2000-01-01' }),
    // the server sends a set-aside (parked) ticket in another lane
    row(74, 'Synthetic parked idea', { kind: 'idea', status: 'parked', lane: 'blocked_waiting', needs_you: false }),
  ];
  await openShell(page, '/views?kind=task', { items, head: 200 });
  const need = page.getByRole('region', { name: 'Needs you, 1 ticket' });
  await expect(need).toBeVisible();
  await expect(need.locator('[data-ticket="FT-73"]')).toBeVisible();
});
