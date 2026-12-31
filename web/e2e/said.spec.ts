import type { Page } from '@playwright/test';
import { expect, test } from './fixtures';
import { mockApi, newState } from './mockapi';

// "Said today" on the Now screen (/now), against a mocked /api/v1/said and
// command route. All data is synthetic.

const row = (n: number, q: string, label = 'relayed') => ({
  comment: `cm-${n}`,
  item: 'FT-1',
  title: 'Synthetic shed',
  said_at: '2026-03-09T17:29',
  label,
  words: 'yes do that',
  hash: `h-${n}`,
  qs: [{ n: 1, q, rec: 'yes', choice: 'yes' }],
});

interface Command {
  mode: string;
  idempotency_key: string;
  ops: { op: string; to: string; hash: string }[];
}

/**
 * Sign in, mock the routes, open /now. The routes here are registered after
 * mockApi, so they answer before it. Serves two answers; a command relabels them. `fail` of the first sends get 500. */
async function openNow(page: Page, fail = 0, rows = [row(8, 'Paint it grey?'), row(7, 'Keep the old light?')]) {
  const sent: Command[] = [];
  await mockApi(page, newState({ signedIn: true }));
  await page.route('**/api/v1/now', (route) =>
    route.fulfill({ json: { waiting_on_you: { count: 0, frees: 0, rows: [] }, rows: [], at_ms: 1 } }),
  );
  await page.route('**/api/v1/said', (route) => {
    const open = rows.filter((r) => r.label === 'relayed').length;
    return route.fulfill({ json: { day: '2026-03-09', total: rows.length, open, more: false, rows } });
  });
  await page.route('**/api/v1/command', (route) => {
    const env = route.request().postDataJSON() as Command;
    sent.push(env);
    if (sent.length <= fail) return route.fulfill({ status: 500, json: { error: 'unavailable' } });
    for (const o of env.ops) {
      const r = rows.find((x) => x.comment === o.to);
      if (r) r.label = o.op === 'confirm_said' ? 'owner_confirmed' : 'disputed';
    }
    return route.fulfill({ json: { ok: true } });
  });
  await page.goto('/now');
  await expect(page.getByTestId('said')).toBeVisible();
  return sent;
}

test('each answer shows its question, the choice and his words, newest first', async ({ page }) => {
  await openNow(page);
  const rows = page.getByTestId('said').locator('li');
  await expect(rows).toHaveCount(2);
  await expect(rows.nth(0)).toContainText('17:29');
  await expect(rows.nth(0)).toContainText('Paint it grey?');
  await expect(rows.nth(0)).toContainText('yes (as advised)');
  await expect(rows.nth(0)).toContainText('yes do that');
  await expect(rows.nth(1)).toContainText('Keep the old light?');
});

test('a standing answer can only be marked wrong, and an older one shows its date', async ({ page }) => {
  await openNow(page, 0, [row(9, 'Merge it?', 'standing'), { ...row(5, 'Keep the old light?'), said_at: '2026-03-07T08:05' }]);
  const standing = page.locator('[data-said="cm-9"]');
  await expect(standing).toContainText('Covered by a standing yes');
  await expect(standing.getByRole('button')).toHaveCount(1);
  await expect(standing.getByRole('button', { name: 'Wrong' })).toBeEnabled();
  await expect(page.locator('[data-said="cm-5"]')).toContainText('03-07 08:05');
  await expect(page.getByTestId('said-all')).toHaveCount(0);
});

test('one tap writes once', async ({ page }) => {
  const sent = await openNow(page);
  const one = page.locator('[data-said="cm-7"]');
  await one.getByRole('button', { name: 'Yes, I said that' }).click();
  await expect(one.getByRole('button', { name: 'Confirmed' })).toBeDisabled();
  expect(sent).toHaveLength(1);
  expect(sent[0]!.mode).toBe('apply');
  expect(sent[0]!.ops).toEqual([{ op: 'confirm_said', to: 'cm-7', hash: 'h-7' }]);
});

test('wrong marks it disputed', async ({ page }) => {
  const sent = await openNow(page);
  const one = page.locator('[data-said="cm-8"]');
  await one.getByRole('button', { name: 'Wrong' }).click();
  await expect(one).toHaveAttribute('data-label', 'disputed');
  expect(sent.map((c) => c.ops)).toEqual([[{ op: 'dispute_said', to: 'cm-8', hash: 'h-8' }]]);
});

test('one tap confirms the whole day in one command', async ({ page }) => {
  const sent = await openNow(page);
  await page.getByTestId('said-all').click();
  await expect(page.getByRole('button', { name: 'Confirmed' })).toHaveCount(2);
  await expect(page.getByTestId('said-all')).toHaveCount(0);
  expect(sent).toHaveLength(1);
  expect(sent[0]!.ops).toEqual([
    { op: 'confirm_said', to: 'cm-8', hash: 'h-8' },
    { op: 'confirm_said', to: 'cm-7', hash: 'h-7' },
  ]);
});

test('a try with no clear answer is sent again with the same key', async ({ page }) => {
  const sent = await openNow(page, 1);
  const yes = page.locator('[data-said="cm-7"]').getByRole('button', { name: 'Yes, I said that' });
  await yes.click();
  await expect(page.getByRole('alert')).toContainText('only saved once');
  await yes.click();
  await expect(page.locator('[data-said="cm-7"]')).toHaveAttribute('data-label', 'owner_confirmed');
  expect(sent).toHaveLength(2);
  expect(sent[1]!.idempotency_key).toBe(sent[0]!.idempotency_key);
});

test('long words take no yes until they are all shown, alone or with the others', async ({ page }) => {
  const words = `${'synthetic words '.repeat(60)}and wipe the old disk`;
  const sent = await openNow(page, 0, [{ ...row(9, 'Keep it?'), words }, row(8, 'Paint it grey?'), row(7, 'Keep the old light?')]);
  const long = page.locator('[data-said="cm-9"]');
  await expect(long).not.toContainText('wipe the old disk');
  await expect(long.getByRole('button', { name: 'Yes, I said that' })).toBeDisabled();
  await expect(page.getByTestId('said-all')).toHaveText('Yes to all 2');
  await long.getByRole('button', { name: 'Show all' }).click();
  await expect(long).toContainText('wipe the old disk');
  await expect(page.getByTestId('said-all')).toHaveText('Yes to all 3');
  const over = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  expect(over).toBeLessThanOrEqual(0);
  await long.getByRole('button', { name: 'Yes, I said that' }).click();
  await expect(long).toHaveAttribute('data-label', 'owner_confirmed');
  expect(sent.map((c) => c.ops)).toEqual([[{ op: 'confirm_said', to: 'cm-9', hash: 'h-9' }]]);
});

test('a long question is folded with a mark and takes no yes until it is all shown', async ({ page }) => {
  await openNow(page, 0, [row(9, `${'synthetic question '.repeat(60)}and wipe the old disk?`)]);
  const line = page.locator('[data-said="cm-9"]');
  await expect(line).toContainText('…');
  await expect(line).not.toContainText('wipe the old disk');
  await expect(line.getByRole('button', { name: 'Yes, I said that' })).toBeDisabled();
  await line.getByRole('button', { name: 'Show all' }).click();
  await expect(line).toContainText('wipe the old disk');
  await expect(line.getByRole('button', { name: 'Yes, I said that' })).toBeEnabled();
});

test('a line with characters he cannot see takes no yes, alone or with the others', async ({ page }) => {
  const blocked = 'This holds characters you cannot see, so it takes no yes.';
  const sent = await openNow(page, 0, [
    { ...row(9, 'Keep it?'), words: 'yes do that<U+E0064>', blocked },
    row(8, 'Paint it grey?'),
    row(7, 'Keep the old light?'),
  ]);
  const bad = page.locator('[data-said="cm-9"]');
  await expect(bad).toContainText('<U+E0064>');
  await expect(bad).toContainText(blocked);
  await expect(bad.getByRole('button', { name: 'Yes, I said that' })).toHaveCount(0);
  await expect(bad.getByRole('button', { name: 'Wrong' })).toBeEnabled();
  await expect(page.getByTestId('said-all')).toHaveText('Yes to all 2');
  await page.getByTestId('said-all').click();
  await expect(page.getByRole('button', { name: 'Confirmed' })).toHaveCount(2);
  expect(sent[0]!.ops.map((o) => o.to)).toEqual(['cm-8', 'cm-7']);
});

test('a line that has only just arrived is listed but not in "Yes to all"', async ({ page }) => {
  await page.clock.install();
  const rows = [row(9, 'Merge it?'), row(8, 'Paint it grey?'), row(7, 'Keep the old light?')];
  const sent = await openNow(page, 0, rows);
  const all = page.getByTestId('said-all');
  await expect(page.getByTestId('said').locator('li')).toHaveCount(3);
  await expect(all).toHaveCount(0);
  await page.clock.runFor(3200);
  await expect(all).toHaveText('Yes to all 3');
  // a fourth lands, and the list is read again after the next tap
  rows.unshift(row(10, 'Wipe the old disk?'));
  await page.locator('[data-said="cm-7"]').getByRole('button', { name: 'Wrong' }).click();
  await expect(page.locator('[data-said="cm-10"]')).toBeVisible();
  await expect(all).toHaveText('Yes to all 2');
  await all.click();
  await expect.poll(() => sent.length).toBe(2);
  expect(sent[1]!.ops.map((o) => o.to)).toEqual(['cm-9', 'cm-8']);
});

test('controls are at least 44 px tall and nothing runs off a phone', async ({ page }) => {
  await openNow(page);
  for (const button of await page.getByTestId('said').getByRole('button').all()) {
    expect((await button.boundingBox())?.height ?? 0).toBeGreaterThanOrEqual(44);
  }
  const over = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  expect(over).toBeLessThanOrEqual(0);
});
