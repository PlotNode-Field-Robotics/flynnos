import { expect, openShell, test } from './fixtures';

// "Today" and the day of a change are this device's, not UTC's (FT-1526).
// The clock is 02:00 UTC in a UTC-7 zone, so locally it is still the day before.

test.use({ timezoneId: 'America/Phoenix' });

test('a ticket due this local day is not past, and the timeline marks the local day', async ({ page }) => {
  await page.clock.setFixedTime(new Date('2026-03-10T02:00:00Z'));
  await openShell(page, '/views?kind=task&layout=timeline', {
    items: [
      { id: 'FT-71', kind: 'task', title: 'Synthetic task due today', status: 'todo', tags: [], updated: Date.parse('2026-03-10T01:00:00Z'), v: 'v:1', seq: 71, due: '2026-03-09' },
    ],
    head: 80,
  });
  const tl = page.locator('[data-ticket-timeline]');
  const entry = tl.locator('li.it').filter({ has: page.locator('[data-ticket="FT-71"]') });
  await expect(tl.locator('[data-today]')).toHaveText('Today · Mar 9');
  await expect(entry).not.toHaveClass(/past/);
  await tl.getByRole('radio', { name: 'Last change' }).click();
  await expect(entry).toContainText('Mon Mar 9');
});
