import { expect, openShell, test } from './fixtures';

// Table, Timeline and Board on a wide window (FT-1676): the whole width until a
// ticket or the New form is open. Desktop only. Every row is synthetic.

const items = [{ id: 'FT-11', kind: 'task', title: 'Water the synthetic tomatoes', status: 'todo', tags: [], updated: 1_760_000_000_000, v: 'v:1', seq: 11 }];

for (const layout of ['table', 'timeline', 'board'] as const) {
  test(`the ${layout} layout takes the whole width until a ticket is opened`, async ({ page }) => {
    await openShell(page, `/views?kind=task&layout=${layout}`, { items, head: 30 });
    const list = page.locator('[data-ticket-list]');
    const pane = page.locator('[data-ticket-pane]');
    const handle = page.locator('[data-split-handle]');
    const widths = () => page.locator('[data-tickets]').evaluate((el) => [el.clientWidth, el.querySelector('[data-ticket-list]')!.clientWidth]);
    const isFull = async () => {
      await expect(pane).toHaveCount(0);
      await expect(handle).toHaveCount(0);
      const [all, own] = await widths();
      expect(own).toBe(all);
    };
    await expect(list.locator('[data-ticket="FT-11"], [data-card="FT-11"]').first()).toBeVisible();
    await isFull();

    // a ticket opens beside the list, and Back gives the width back
    await list.locator('a[href="/i/FT-11"]').first().click();
    await expect(page).toHaveURL(/\/i\/FT-11$/);
    await expect(pane).toContainText('FT-11');
    await expect(handle).toHaveCount(1);
    await page.goBack();
    await isFull();

    // so does the New ticket form
    await page.getByRole('button', { name: 'New ticket' }).click();
    await expect(pane.locator('[data-new-ticket]')).toBeVisible();
    await expect(handle).toHaveCount(1);
    await pane.locator('[data-new-ticket-cancel]').click();
    await isFull();
  });
}

test('a reload with a ticket open keeps the list as it was filtered (FT-2010)', async ({ page }) => {
  const two = [...items, { ...items[0]!, id: 'FT-12', title: 'Paint the synthetic fence', seq: 12 }];
  await openShell(page, '/views?kind=task&q=tomatoes', { items: two, head: 30 });
  const list = page.locator('[data-ticket-list]');
  await list.locator('a[href="/i/FT-11"]').first().click();
  await expect(page).toHaveURL(/\/i\/FT-11$/);
  await page.reload();
  await expect(list.locator('[data-ticket="FT-11"]')).toBeVisible();
  await expect(list.locator('[data-ticket="FT-12"]')).toHaveCount(0);
});
