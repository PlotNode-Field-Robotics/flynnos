import { expect, openMenu, test } from './fixtures';
import { mockApi, newState, type MockState } from './mockapi';

// FT-2022: one answer to what waits on him, on Home, the bell and Now.
// Made-up data only.

const RULES = {
  total: 3,
  rules: [1, 2, 3].map((n) => ({
    kind: 'rule',
    id: `RL-${900 + n}`,
    v: 'v:1',
    text: `Synthetic rule ${n}: keep the made-up lamp off.`,
    replaces: [],
    rejectable: true,
  })),
  procedures: [],
};

function waiting(proposals: unknown): MockState {
  const state = newState({ signedIn: true });
  state.home.digest = {
    ...state.home.digest,
    proposals,
    needs_flynn: { total: 0, rows: [] },
    focus: { asks: { total: 1, rows: [{ id: 'FT-77777', kind: 'task', title: 'Synthetic ask with a title long enough to wrap on a narrow phone screen' }] }, doing: { total: 0, rows: [] }, waiting: { total: 0, rows: [] } },
  };
  return state;
}

test('regression_2022_rules_wait_on_him: Home, the bell and Now count the rules as one row', async ({ page }) => {
  await mockApi(page, waiting(RULES));
  await page.route('**/api/v1/now', (route) => route.fulfill({ json: { waiting_on_you: { count: 0, frees: 0, rows: [] }, rows: [], at_ms: Date.now() } }));
  await page.goto('/');
  const needs = page.locator('[data-focus="needs"]');
  await expect(needs.getByRole('heading')).toHaveText('Needs you 1');
  await expect(needs.getByRole('link', { name: '3 rules wait for your yes' })).toBeVisible();
  await expect(page.getByTestId('the-line')).not.toContainText('All quiet');
  // the rules row and the mock's one other notice
  await expect(page).toHaveTitle(/^\(2\) /);

  // regression_2022_ids_stay_whole: the id is one line
  const id = page.locator('[data-focus="asks"] .mono');
  expect(await id.evaluate((e) => e.getClientRects().length === 1 && e.getBoundingClientRect().height < 30)).toBe(true);

  await page.goto('/now');
  const main = page.getByRole('main');
  await expect(main.getByRole('heading', { name: 'Waiting on you: 1' })).toBeVisible();
  await main.getByRole('link', { name: '3 rules wait for your yes' }).click();
  const heading = page.getByRole('heading', { name: /Rules waiting for you/ });
  await expect(heading).toBeInViewport();
  // regression_2010_rules_link_lands_on_the_heading: not under the sticky top bar
  await expect
    .poll(() => heading.evaluate((h) => h.getBoundingClientRect().top - document.querySelector('header')!.getBoundingClientRect().bottom))
    .toBeGreaterThanOrEqual(0);

  await page.goto('/work');
  const waitingBlock = page.getByRole('region', { name: 'Waiting on Flynn' });
  await expect(waitingBlock.getByRole('link', { name: '3 rules wait for your yes' })).toBeVisible();
  await expect(waitingBlock).not.toContainText('Nothing is waiting on you');
  await page.goto('/now');

  const nav = await openMenu(page);
  await nav.getByRole('button', { name: /Notifications/ }).click();
  const list = page.getByRole('region', { name: 'Notifications' });
  await expect(list.locator('[data-notice="proposals"]')).toContainText('3 rules wait for your yes');
  // it goes when the rules are decided, not by clearing
  await expect(list.locator('li', { has: page.locator('[data-notice="proposals"]') }).getByRole('button')).toHaveCount(0);
  await list.locator('[data-notice="proposals"]').click();
  await expect(page.getByRole('heading', { name: /Rules waiting for you/ })).toBeInViewport();
});

test('with nothing proposed there is no such row', async ({ page }) => {
  await mockApi(page, waiting(undefined));
  await page.goto('/');
  await expect(page.locator('[data-focus="needs"]')).toContainText('Nothing here.');
  await expect(page.getByRole('main')).not.toContainText('for your yes');
  await expect(page).toHaveTitle(/^\(1\) /);
});

test('regression_2022_now_and_kora_in_the_menu', async ({ page }) => {
  await mockApi(page, newState({ signedIn: true }));
  await page.goto('/');
  const nav = await openMenu(page);
  await expect(nav.getByRole('link', { name: 'Now', exact: true })).toHaveAttribute('href', '/now');
  await expect(nav.getByRole('link', { name: 'Kora', exact: true })).toHaveAttribute('href', '/kora');
});

test('regression_2022_rule_page_in_plain_words', async ({ page }) => {
  const state = newState({ signedIn: true });
  const field = (name: string, value: string) => ({ name, type: 'text', value });
  state.detail['RL-901'] = {
    ...(state.detail['FT-25'] as object),
    id: 'RL-901',
    kind: 'rule',
    title: null,
    claim: null,
    fields: [field('text', 'Synthetic rule: keep the made-up lamp off at night.'), field('state', 'proposed'), field('goes_live', 'on_confirm')],
  } as never;
  await mockApi(page, state);
  await page.goto('/i/RL-901');
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('RL-901 Synthetic rule: keep the made-up lamp off at night.');
  await expect(page.locator('[data-field="state"]')).toHaveText('Waits for your yes');
  await expect(page.locator('[data-field="goes_live"]')).toHaveText('Live as soon as you confirm');
});

test('regression_2022_cleared_rows_still_wait, and no button that does nothing', async ({ page }) => {
  const state = waiting(undefined);
  const row = (id: string, more: object) => ({ id, kind: 'task', title: `Synthetic ${id}`, v: 'v:1', ...more });
  (state.home.digest as Record<string, unknown>).needs_flynn = {
    total: 3,
    rows: [row('FT-901', { cleared: true }), row('FT-902', { acts: 'later', wait_no: 4 }), row('FT-903', { acts: 'open' })],
  };
  await mockApi(page, state);
  await page.goto('/');
  const needs = page.locator('[data-focus="needs"]');
  await expect(needs.getByRole('heading')).toHaveText('Needs you 3');
  await expect(needs).toContainText('Synthetic FT-901');

  const nav = await openMenu(page);
  await nav.getByRole('button', { name: /Notifications/ }).click();
  const list = page.getByRole('region', { name: 'Notifications' });
  await expect(list).toContainText('1 cleared from this list, still waiting.');
  const later = list.getByRole('group', { name: 'Actions for FT-902' });
  await expect(later.getByRole('button', { name: 'Not now' })).toBeVisible();
  await expect(later.getByRole('button', { name: 'Done' })).toHaveCount(0);
  const open = list.getByRole('group', { name: 'Actions for FT-903' });
  await expect(open.getByRole('link', { name: 'Open' })).toBeVisible();
  await expect(open.getByRole('button')).toHaveCount(0);
});
