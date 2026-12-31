import { expect, test } from './fixtures';
import { mockApi, newState } from './mockapi';

// FT-2022: the Focus section on Home. Synthetic data only.

const rows = (from: number, n: number) => Array.from({ length: n }, (_, i) => ({ id: `FT-${from + i}`, kind: 'task', title: `Synthetic job ${from + i}` }));

test('Home shows the four groups with their counts, a row opens and the full list is one tap away', async ({ page }) => {
  const state = newState({ signedIn: true });
  state.home.digest = {
    ...state.home.digest,
    needs_flynn: { total: 1, rows: rows(970, 1) },
    focus: { asks: { total: 0, rows: [] }, doing: { total: 8, rows: rows(980, 5) }, waiting: { total: 1, rows: rows(990, 1) } },
  };
  await mockApi(page, state);
  await page.goto('/');
  // Home is still what opens
  await expect(page.getByRole('heading', { name: 'Home' })).toBeVisible();
  const focus = page.getByRole('region', { name: 'Focus' });
  await expect(focus.locator('[data-focus="asks"]')).toContainText('Nothing here.');
  await expect(focus.locator('[data-focus="needs"]')).toContainText('FT-970');
  await expect(focus.locator('[data-focus="doing"] li')).toHaveCount(5);
  await focus.locator('[data-focus="doing"]').getByRole('link', { name: 'And 3 more' }).click();
  await expect(page).toHaveURL(/\/views\?.*lane=progress/);
  await page.goBack();
  await focus.getByRole('link', { name: /FT-990/ }).click();
  await expect(page).toHaveURL(/\/i\/FT-990$/);
});

test('a server with no groups draws no Focus section', async ({ page }) => {
  await mockApi(page, newState({ signedIn: true }));
  await page.goto('/');
  await expect(page.getByRole('heading', { name: 'Since you last looked' })).toBeVisible();
  await expect(page.getByRole('region', { name: 'Focus' })).toHaveCount(0);
});
