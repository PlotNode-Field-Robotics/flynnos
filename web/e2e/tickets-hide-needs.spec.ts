import { expect, openShell, test } from './fixtures';
import type { MockItem } from './mockapi';

// Hide FlynnOS and Needs you (FT-1674). Every row is synthetic.

const row = (n: number, title: string, over: Partial<MockItem> = {}): MockItem => ({
  id: `FT-${n}`,
  kind: 'task',
  title,
  status: 'todo',
  tags: [],
  updated: 1_760_000_000_000 + n * 1000,
  v: 'v:1',
  seq: n,
  ...over,
});

test('Hide FlynnOS never hides a ticket that needs Flynn, nor drops it from the count', async ({ page }) => {
  await openShell(page, '/views?kind=task', {
    items: [
      row(11, 'Synthetic home question', { status: 'waiting', category: 'home', lane: 'needs_flynn', needs_you: true }),
      row(12, 'Synthetic build question', { status: 'waiting', category: 'flynnos', lane: 'needs_flynn', needs_you: true }),
      row(13, 'Synthetic kernel question', { status: 'waiting', category: 'flynnos.kernel', lane: 'needs_flynn' }),
      row(14, 'Synthetic build job', { category: 'flynnos' }),
    ],
    head: 20,
  });
  const needs = page.locator('[data-lane="needs"]');
  await expect(needs).toHaveText(/Needs you\s*3/);
  await page.getByRole('switch', { name: 'Hide FlynnOS' }).check();
  // the plain FlynnOS ticket goes; the two that wait stay, pinned and counted
  await expect(page.locator('[data-ticket="FT-14"]')).toHaveCount(0);
  await expect(needs).toHaveText(/Needs you\s*3/);
  const pinned = page.locator('section.need [data-ticket]');
  await expect(pinned).toHaveCount(3);
  for (const id of ['FT-11', 'FT-12', 'FT-13']) await expect(page.locator(`section.need [data-ticket="${id}"]`)).toBeVisible();
});
