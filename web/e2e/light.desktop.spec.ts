import { expect, test } from './fixtures';
import { mockApi, newState } from './mockapi';

// The sidebar's share of Light as status (FT-263): words beside the edge, a
// 44px link to Home, and the count in the Home item. Desktop only: the
// sidebar is not shown on a phone.

test('the sidebar says the state in words and links to Home', async ({ page }) => {
  const state = newState({ signedIn: true });
  await mockApi(page, state);
  await page.goto('/');
  const status = page.getByTestId('light-status');
  // one question waiting and one device down in the stock mock
  await expect(status).toHaveText('2 need a look');
  const box = await status.boundingBox();
  expect(box?.height ?? 0).toBeGreaterThanOrEqual(44);
  await expect(page.locator('nav.sidebar').getByTestId('light-badge')).toContainText('2');
  await expect(page.locator('nav.sidebar')).toHaveAttribute('data-light', 'needs');
});

test('the sidebar says all quiet only when both answers say so', async ({ page }) => {
  const state = newState({ signedIn: true });
  const h = state.home.health as Record<string, any>; // eslint-disable-line @typescript-eslint/no-explicit-any
  h.devices = { worst: null, checked: 0, off: 0, targets: [] };
  state.home.digest = { ...state.home.digest, needs_flynn: { total: 0, rows: [] } };
  await mockApi(page, state);
  await page.goto('/');
  await expect(page.getByTestId('light-status')).toHaveText('All quiet');
  await expect(page.locator('nav.sidebar').getByTestId('light-badge')).toHaveCount(0);
});

test('with no answers the sidebar says no readings yet', async ({ page }) => {
  const state = newState({ signedIn: true });
  state.home.fail = true;
  await mockApi(page, state);
  await page.goto('/');
  await expect(page.getByTestId('light-status')).toHaveText('No readings yet');
});
