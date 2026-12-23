import { expect, openShell, test } from './fixtures';
import { newLoops } from './mockapi';

// Checkpoints and open loops (/loops) against a mocked /api/v1/loops. All
// data is synthetic.

test('All screens has one entry to the screen, and it opens', async ({ page }) => {
  await openShell(page, '/more');
  await page.getByRole('button', { name: /Checkpoints and open loops/ }).click();
  await expect(page).toHaveURL(/\/loops$/);
  await expect(page.getByRole('heading', { name: 'Checkpoints and open loops' })).toBeVisible();
});

test('each project shows its latest checkpoint and its open loops, oldest first, with real ages', async ({ page }) => {
  const state = await openShell(page, '/loops');
  const shed = page.locator('[data-project="PJ-1"]');
  await expect(shed.getByRole('heading', { level: 2 })).toContainText('Synthetic shed');
  const cp = shed.getByTestId('checkpoint');
  await expect(cp).toContainText('Walls are up, roof next');
  await expect(cp.locator('[data-list="done"]')).toContainText('Walls framed');
  await expect(cp.locator('[data-list="decided"]')).toContainText('F-9');
  await expect(cp.locator('[data-list="next"]')).toContainText('Order roofing');
  await expect(cp.locator('[data-list="blocked"]')).toContainText('Waiting on timber');
  await expect(cp).toContainText('by desk-a, 3 hours ago, 2 checkpoints in all');
  const rows = shed.getByTestId('loops').locator('li');
  await expect(rows).toHaveCount(2);
  await expect(rows.nth(0)).toContainText('OL-3');
  await expect(rows.nth(0)).toContainText('Open 4 days');
  await expect(rows.nth(0)).toContainText('Owed by Flynn');
  await expect(rows.nth(1)).toContainText('Open 1 minute');
  await expect(rows.nth(1)).toContainText('Owed by desk-b');
  // every row links to its record, and a loop about an item links there too
  await expect(rows.nth(0).locator('a.row')).toHaveAttribute('href', '/i/OL-3');
  await expect(rows.nth(0).locator('a.about')).toHaveAttribute('href', '/i/SP-1');
  await expect(shed.getByRole('link', { name: 'Synthetic shed' })).toHaveAttribute('href', '/i/PJ-1');
  // one read, no writes
  expect(state.calls.filter((c) => c.includes('/loops'))).toEqual(['GET /loops']);
});

test('a project with nothing says so and never shows sample rows', async ({ page }) => {
  await openShell(page, '/loops');
  const fence = page.locator('[data-project="PJ-2"]');
  await expect(fence.getByTestId('no-checkpoint')).toBeVisible();
  await expect(fence.getByTestId('no-loops')).toBeVisible();
  await expect(fence.locator('li')).toHaveCount(0);
});

test('loops with no project are grouped last, and record text is only ever text', async ({ page }) => {
  await openShell(page, '/loops');
  const none = page.locator('[data-project="none"]');
  await expect(none.getByRole('heading', { level: 2 })).toHaveText('No project');
  await expect(none.getByTestId('loops')).toContainText('<b>not bold</b> water the plants');
  await expect(none.locator('b')).toHaveCount(0);
  await expect(none.getByTestId('loops')).toContainText('No owner named');
  const last = page.locator('[data-project]').last();
  await expect(last).toHaveAttribute('data-project', 'none');
});

test('with nothing at all, it says there is nothing', async ({ page }) => {
  await openShell(page, '/loops', {
    loops: {
      now_ms: 1,
      head: 0,
      loops_total: 0,
      projects_total: 0,
      projects: [],
      no_project: { checkpoint: null, loops: { total: 0, more: false, rows: [] } },
    },
  });
  await expect(page.getByTestId('no-projects')).toBeVisible();
  await expect(page.getByText('0 open loops.')).toBeVisible();
});

test('a failed first read shows no data, only the failure and a way to retry', async ({ page }) => {
  const state = await openShell(page, '/loops', { loopsStatus: 500 });
  const stale = page.getByTestId('stale');
  await expect(stale).toContainText('Nothing is shown because nothing has been read');
  await expect(page.locator('[data-project]')).toHaveCount(0);
  state.loopsStatus = 200;
  await stale.getByRole('button', { name: 'Try again' }).click();
  await expect(page.getByTestId('stale')).toHaveCount(0);
  await expect(page.locator('[data-project="PJ-1"]')).toBeVisible();
});

test('a failed refresh keeps the last answer, marked out of date, with when it was read (RL-16)', async ({ page }) => {
  const state = await openShell(page, '/loops');
  await expect(page.locator('[data-project="PJ-1"]')).toBeVisible();
  state.loopsStatus = 500;
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  const stale = page.getByTestId('stale');
  await expect(stale).toContainText('This is out of date: last read');
  await expect(stale).toHaveAttribute('data-state', 'stale');
  await expect(page.getByTestId('loops-body')).toHaveAttribute('data-state', 'stale');
  // the old rows are still there, but no fresh count claims to be current
  await expect(page.locator('[data-loop="OL-3"]')).toBeVisible();
  await expect(page.getByTestId('read')).toHaveCount(0);
  // and it recovers by itself when the server answers again
  state.loopsStatus = 200;
  state.loops = { ...newLoops(), loops_total: 3 };
  await stale.getByRole('button', { name: 'Try again' }).click();
  await expect(page.getByTestId('stale')).toHaveCount(0);
  await expect(page.getByTestId('read')).toContainText('3 open loops');
});

test('controls are at least 44 px tall', async ({ page }) => {
  await openShell(page, '/loops');
  for (const sel of ['[data-loop="OL-3"] a.row', '[data-loop="OL-3"] a.about', '[data-project="PJ-1"] h2 a']) {
    const box = await page.locator(sel).boundingBox();
    expect(box?.height ?? 0, sel).toBeGreaterThanOrEqual(44);
  }
  await openShell(page, '/loops', { loopsStatus: 500 });
  const btn = await page.getByRole('button', { name: 'Try again' }).boundingBox();
  expect(btn?.height ?? 0).toBeGreaterThanOrEqual(44);
  expect(btn?.width ?? 0).toBeGreaterThanOrEqual(44);
});

test('signed out, the screen goes to sign-in and shows nothing', async ({ page }) => {
  await page.goto('/loops');
  await expect(page).toHaveURL(/\/signin$/);
  await expect(page.getByText('Synthetic shed')).toHaveCount(0);
});

test('ids and addresses in a loop are links of their own, and the rest of the row opens the loop (FT-1677)', async ({ page }) => {
  const loops = newLoops() as { no_project: { loops: { rows: { text: string }[] } } };
  loops.no_project.loops.rows[0]!.text = 'Finish FT-2 per https://example.test/plan';
  await openShell(page, '/loops', { loops });
  const row = page.locator('[data-loop="OL-4"]');
  await expect(row.getByRole('link', { name: 'FT-2' })).toHaveAttribute('href', '/i/FT-2');
  await expect(row.getByRole('link', { name: 'https://example.test/plan' })).toHaveAttribute('href', 'https://example.test/plan');
  await row.getByRole('link', { name: 'FT-2' }).click();
  await expect(page).toHaveURL(/\/i\/FT-2$/);
  await page.goBack();
  await row.getByText('Open 2 days').click({ force: true });
  await expect(page).toHaveURL(/\/i\/OL-4$/);
});
