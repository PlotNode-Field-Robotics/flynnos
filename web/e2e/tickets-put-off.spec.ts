import { expect, openShell, test } from './fixtures';
import type { MockItem } from './mockapi';

// regression_2022_put_off_in_ticket_list (FT-2022): "Not now" puts a ticket
// off, and the ticket list must not go on saying it needs him. The server's
// row keeps its lane (it does not change when the day comes), so the list
// reads `start`. Every row is synthetic.

const row = (n: number, title: string, over: Partial<MockItem> = {}): MockItem => ({
  id: `FT-${n}`,
  kind: 'task',
  title,
  status: 'waiting',
  tags: [],
  updated: 1_760_000_000_000 + n * 1000,
  v: 'v:1',
  seq: n,
  category: 'home',
  lane: 'needs_flynn',
  needs_you: true,
  ...over,
});

test('a ticket put off to a later day does not say it needs you; one whose day came does', async ({ page }) => {
  await openShell(page, '/views?kind=task', {
    items: [row(21, 'Synthetic put off', { start: '2999-01-01' }), row(22, 'Synthetic day came', { start: '2000-01-01' }), row(23, 'Synthetic no date'), row(24, 'Synthetic put off, being done', { status: 'doing', start: '2999-01-01' })],
    head: 30,
  });
  await expect(page.locator('[data-lane="needs"]')).toHaveText(/Needs you\s*2/);
  await expect(page.locator('section.need [data-ticket]')).toHaveCount(2);
  await expect(page.locator('section.need [data-ticket="FT-21"]')).toHaveCount(0);
  await expect(page.locator('[data-lane="waiting"]')).toHaveText(/Blocked or waiting\s*1/);
  // as Focus counts it: put off, a ticket being done is still in progress
  await expect(page.locator('[data-lane="progress"]')).toHaveText(/In progress\s*1/);
});
