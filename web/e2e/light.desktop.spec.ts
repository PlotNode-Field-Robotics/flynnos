import { expect, test } from './fixtures';
import { mockApi, newState } from './mockapi';

// The sidebar's share of Light as status (FT-263): the edge in the state's
// colour. Desktop only: the docked sidebar is not shown on a phone.
//
// FT-541 audit: the words beside the edge ("2 need a look", the coloured dot)
// and the count beside Home are gone on purpose; what needs a look is listed
// under Notifications with the count in a bubble (notifications.spec.ts).
// These tests used to read the words and the Home badge; they check that the
// edge still follows the same real answer and that the old line stays gone.

test('the sidebar edge says the state; no words line, no dot, no Home count', async ({ page }) => {
  const state = newState({ signedIn: true });
  await mockApi(page, state);
  await page.goto('/');
  const nav = page.locator('nav.sidebar');
  // one question waiting and one device down in the stock mock
  await expect(nav).toHaveAttribute('data-light', 'needs');
  await expect(nav.getByTestId('bell-count')).toContainText('2');
  await expect(page.getByTestId('light-status')).toHaveCount(0);
  await expect(nav.getByTestId('light-badge')).toHaveCount(0);
  await expect(nav.getByText(/need a look/)).toHaveCount(0);
});

test('the sidebar edge says all quiet only when both answers say so', async ({ page }) => {
  const state = newState({ signedIn: true });
  const h = state.home.health as Record<string, any>; // eslint-disable-line @typescript-eslint/no-explicit-any
  h.devices = { worst: null, checked: 0, off: 0, targets: [] };
  state.home.digest = { ...state.home.digest, needs_flynn: { total: 0, rows: [] } };
  await mockApi(page, state);
  await page.goto('/');
  await expect(page.locator('nav.sidebar')).toHaveAttribute('data-light', 'ok');
  await expect(page.locator('nav.sidebar').getByTestId('bell-count')).toHaveCount(0);
});

test('with no answers the sidebar edge says unknown', async ({ page }) => {
  const state = newState({ signedIn: true });
  state.home.fail = true;
  await mockApi(page, state);
  await page.goto('/');
  await expect(page.getByRole('main')).toBeVisible();
  await expect(page.locator('nav.sidebar')).toHaveAttribute('data-light', 'unknown');
});
