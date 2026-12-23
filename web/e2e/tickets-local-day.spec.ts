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

// The home zone wins over the device's (FT-1781): the device is already on the
// 10th, the home is still on the 9th.
test.describe('a device away from home', () => {
  test.use({ timezoneId: 'Asia/Tokyo' });

  test('counts days where the home is', async ({ page }) => {
    await page.clock.setFixedTime(new Date('2026-03-10T02:00:00Z'));
    await openShell(page, '/views?kind=task&layout=timeline', {
      timeZone: 'Pacific/Honolulu',
      items: [
        { id: 'FT-72', kind: 'task', title: 'Synthetic task due today', status: 'todo', tags: [], updated: Date.parse('2026-03-10T01:00:00Z'), v: 'v:1', seq: 72, due: '2026-03-09' },
      ],
      head: 80,
    });
    const tl = page.locator('[data-ticket-timeline]');
    const entry = tl.locator('li.it').filter({ has: page.locator('[data-ticket="FT-72"]') });
    await expect(tl.locator('[data-today]')).toHaveText('Today · Mar 9');
    await expect(entry).not.toHaveClass(/past/);
  });

  test('forgets the home zone on sign-out', async ({ page }) => {
    const kept = () => page.evaluate(() => localStorage.getItem('flynnos.zone'));
    await openShell(page, '/security', { timeZone: 'Pacific/Honolulu' });
    await expect.poll(kept).toBe('Pacific/Honolulu');
    await page.getByRole('button', { name: 'Sign out', exact: true }).click();
    await expect(page.getByRole('button', { name: 'Sign in with a passkey' })).toBeVisible();
    await expect.poll(kept).toBeNull();
  });
});
