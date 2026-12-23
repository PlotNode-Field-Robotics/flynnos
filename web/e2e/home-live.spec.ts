import { expect, test } from './fixtures';
import { mockApi, newState } from './mockapi';

// Home's top line and device tiles (FT-1669, FT-1670). Synthetic data only.

test('when something needs a look the top line does not say there are no readings', async ({ page }) => {
  // the mock has a question waiting and one device down, with fresh readings
  await mockApi(page, newState({ signedIn: true }));
  await page.goto('/');
  const line = page.getByTestId('the-line');
  await expect(line).toContainText('1 device is down.');
  await expect(line).toHaveAttribute('data-light', 'needs');
  await expect(line).not.toContainText('No readings yet.');
  await expect(line.locator('[data-phrase="state"]')).toHaveCount(0);
});

test('switched-off watches are counted as not shown, not as more devices', async ({ page }) => {
  const state = newState({ signedIn: true });
  // as the server sends it: switched-off watches are not among the targets
  state.home.health = {
    ...state.home.health,
    devices: { ...(state.home.health.devices as object), off: 5 },
  };
  await mockApi(page, state);
  await page.goto('/');
  await expect(page.locator('[data-tile^="device-"]')).toHaveCount(2);
  const main = page.getByRole('main');
  await expect(main).toContainText('5 switched-off watches are not shown.');
  await expect(main).not.toContainText('more switched off');
});
