import { expect, test } from './fixtures';
import { mockApi, newState } from './mockapi';

// Home's top line and its one Devices line (FT-1669, FT-1670). Synthetic data only.

test('when something needs a look the top line does not say there are no readings', async ({ page }) => {
  // the mock has a question waiting and one device down, with fresh readings
  await mockApi(page, newState({ signedIn: true }));
  await page.goto('/');
  const line = page.getByTestId('the-line');
  await expect(line).toContainText('1 watched address is down: Synthetic router.');
  await expect(line).toHaveAttribute('data-light', 'needs');
  await expect(line).not.toContainText('No readings yet.');
  await expect(line.locator('[data-phrase="state"]')).toHaveCount(0);
});

test('Home shows one Devices line with the Devices screen numbers, and it leads there', async ({ page }) => {
  // the mock's device records differ from its watch list (one watch is down)
  await mockApi(page, newState({ signedIn: true }));
  await page.goto('/');
  const line = page.getByTestId('devices-line').getByRole('link');
  await expect(line).toHaveText('Devices: 1 up, 1 off, 2 not known yet, 1 screen, 1 waiting.');
  await expect(page.getByTestId('devices-line')).toHaveAttribute('data-needs', 'true');
  await expect(page.locator('[data-tile^="device-"]')).toHaveCount(0);
  // the top line names a down watch, so only the health section (where the tiles were) is checked
  await expect(page.locator('section[aria-labelledby="h-health"]')).not.toContainText('Synthetic router');
  await line.click();
  await expect(page).toHaveURL(/\/devices$/);
  await expect(page.getByTestId('counts')).toHaveText('1 up, 1 off, 2 not known yet, 1 screen, 1 waiting.');
});

test('when the devices cannot be read Home says so instead of counting zero', async ({ page }) => {
  const state = newState({ signedIn: true });
  state.devicesStatus = 500;
  state.devices = { error: 'internal' };
  await mockApi(page, state);
  await page.goto('/');
  const line = page.getByTestId('devices-line');
  await expect(line).toHaveText('Devices: cannot load them right now.');
  await expect(line.getByRole('link')).toHaveAttribute('href', '/devices');
});

const watch = (n: number, state: string) => ({ id: `dev-${n}`, name: `Synthetic watch ${n}`, state, word: state === 'up' ? 'Up' : 'Down', important: false });

test('several down watches are named up to three, then counted', async ({ page }) => {
  const state = newState({ signedIn: true });
  const targets = [1, 2, 3, 4, 5].map((n) => watch(n, 'down'));
  state.home.health = { ...state.home.health, devices: { worst: 'down', checked: 5, off: 0, targets } };
  await mockApi(page, state);
  await page.goto('/');
  await expect(page.getByTestId('the-line').locator('[data-phrase="devices"]')).toHaveText(
    '5 watched addresses are down: Synthetic watch 1, Synthetic watch 2, Synthetic watch 3, and 2 more.',
  );
});

test('with no watch down Home names none', async ({ page }) => {
  const state = newState({ signedIn: true });
  state.home.health = { ...state.home.health, devices: { worst: null, checked: 1, off: 0, targets: [watch(1, 'up')] } };
  await mockApi(page, state);
  await page.goto('/');
  await expect(page.getByTestId('the-line')).toContainText('since you looked');
  await expect(page.getByTestId('the-line').locator('[data-phrase="devices"]')).toHaveCount(0);
  await expect(page.getByRole('main')).not.toContainText('Synthetic watch 1');
});

test('a failed refresh keeps the last counts and marks them stale', async ({ page }) => {
  const state = newState({ signedIn: true });
  await mockApi(page, state);
  await page.goto('/');
  const line = page.getByTestId('devices-line');
  const counts = 'Devices: 1 up, 1 off, 2 not known yet, 1 screen, 1 waiting.';
  await expect(line).toHaveText(counts);
  state.devicesStatus = 500;
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  await expect(line).toHaveText(`${counts} Stale: cannot refresh. This is the last answer.`);
});
