import { expect, test } from './fixtures';
import { mockApi, newState, type HomeMock } from './mockapi';
import type { Page } from '@playwright/test';

// Home (stage 3): the greeting, the "since you last looked" digest and the
// health strip. The API is mocked with synthetic data (mockapi.ts); the real
// routes and the digest logic are tested in Rust (crates/flynnos-portal-api,
// crates/flynnosd). What is checked here: the page shows what the server says,
// leaves out what it does not say, and every action has a visible control.

async function openHome(page: Page, tweak: (h: HomeMock) => void = () => {}) {
  const state = newState({ signedIn: true });
  tweak(state.home);
  await mockApi(page, state);
  await page.goto('/');
  await expect(page.getByRole('heading', { name: 'Since you last looked' })).toBeVisible();
  return state;
}

test('the greeting follows this device clock when the page runs', async ({ page }) => {
  for (const [time, word] of [
    ['2026-03-01T09:30:00', 'morning'],
    ['2026-03-01T14:00:00', 'afternoon'],
    ['2026-03-01T19:45:00', 'evening'],
    ['2026-03-01T03:10:00', 'evening'],
  ] as const) {
    await page.clock.setFixedTime(new Date(time));
    await openHome(page);
    await expect(page.getByTestId('greeting')).toHaveText(`Good ${word}, Flynn. Welcome back to the Grid`);
  }
});

test('the digest is grouped by workstream, with outcomes, and leaves what needs Flynn to Notifications', async ({ page }) => {
  await openHome(page);
  const main = page.getByRole('main');
  await expect(page.getByRole('heading', { name: 'synthetic.alpha' })).toBeVisible();
  await expect(page.getByRole('heading', { name: 'synthetic.beta' })).toBeVisible();
  await expect(main.locator('[data-outcome="shipped"]')).toContainText('Shipped 2');
  await expect(main.locator('[data-outcome="shipped"]')).toContainText('FT-11 Synthetic shipped thing');
  await expect(main.locator('[data-outcome="stuck"]')).toContainText('Stuck 1');
  await expect(main.locator('[data-outcome="opened"]')).toContainText('FT-14');
  await expect(page.getByTestId('window')).toContainText('Since you marked caught up');
  // what waits on Flynn is under Notifications, not on Home (FT-541 audit 2)
  await expect(page.getByRole('heading', { name: 'Needs you' })).toHaveCount(0);
  await expect(main).not.toContainText('Synthetic question for the owner');
  await expect(main).toContainText('Synthetic open loop');
});

test('with no catch-up point the digest claims nothing, then Mark caught up sets one', async ({ page }) => {
  const state = await openHome(page, (h) => {
    h.digest = { ...h.digest, mode: 'none', since: null, since_ms: null, changed_total: 0, groups: [] };
  });
  const main = page.getByRole('main');
  await expect(main).toContainText('No catch-up point is set');
  // it never claims "nothing changed" when it has nothing to compare with
  await expect(main).not.toContainText('Nothing has changed');
  await expect(main.locator('[data-outcome]')).toHaveCount(0);
  await page.getByRole('button', { name: 'Mark caught up' }).click();
  await expect(main).toContainText('Marked caught up');
  await expect(main).toContainText('Nothing has changed');
  expect(state.home.caughtUp).toEqual([40]);
});

test('Mark caught up sends the head that was on screen and then lists nothing', async ({ page }) => {
  const state = await openHome(page);
  await page.getByRole('button', { name: 'Mark caught up' }).click();
  await expect(page.getByRole('main')).toContainText('Nothing has changed');
  await expect(page.getByRole('main').locator('[data-outcome]')).toHaveCount(0);
  expect(state.home.caughtUp).toEqual([40]);
});

test('looking back a day shows that window and back goes to the mark', async ({ page }) => {
  const state = await openHome(page);
  await page.getByRole('button', { name: 'Look back a day' }).click();
  await expect(page.getByTestId('window')).toHaveText('In the last day');
  await expect(page.getByRole('main')).toContainText('Synthetic older thing');
  expect(state.urls.some((u) => u.includes('/api/v1/home/digest?hours=24'))).toBe(true);
  // looking back does not move the mark
  expect(state.home.caughtUp).toEqual([]);
  await page.getByRole('button', { name: 'Look back a week' }).click();
  await expect(page.getByTestId('window')).toHaveText('In the last week');
  await page.getByRole('button', { name: 'Back to since last caught up' }).click();
  await expect(page.getByTestId('window')).toContainText('Since you marked caught up');
});

test('the health strip shows real readings, leaves out what was not collected, and lists devices worst first', async ({ page }) => {
  await openHome(page);
  const arcade = page.locator('[data-tile="arcade"]');
  await expect(arcade).toContainText('Up');
  await expect(arcade).toContainText('CPU 12%');
  await expect(arcade).toContainText('Memory 40%');
  await expect(arcade).toContainText('Disk 51%');
  // temperature, updates and backup were not collected: not shown, not zero
  await expect(arcade).not.toContainText('Temperature');
  await expect(arcade).not.toContainText('update');
  await expect(arcade).not.toContainText('Backup');
  const devices = page.locator('[data-tile^="device-"]');
  await expect(devices).toHaveCount(2);
  await expect(devices.first()).toContainText('Synthetic router');
  await expect(devices.first()).toContainText('Down');
  await expect(devices.first()).toContainText('does not answer');
  await expect(devices.nth(1)).toContainText('Up');
  await expect(page.locator('[data-tile="portal"]')).toContainText('Answering');
});

test('with no devices watched and no readings the strip says so instead of showing zeros', async ({ page }) => {
  await openHome(page, (h) => {
    h.health = {
      ...h.health,
      arcade: { ...(h.health.arcade as object), state: 'unknown', age_s: null, cpu_pct: null, memory_pct: null, disk_pct: null },
      devices: { worst: null, checked: 0, off: 0, targets: [] },
    };
  });
  const arcade = page.locator('[data-tile="arcade"]');
  await expect(arcade).toContainText('No readings yet');
  await expect(arcade).not.toContainText('CPU');
  await expect(page.getByRole('main')).toContainText('No devices are being watched yet');
  await expect(page.locator('[data-tile^="device-"]')).toHaveCount(0);
});

test('a failing server shows plain errors and no numbers', async ({ page }) => {
  await mockApi(page, (() => {
    const s = newState({ signedIn: true });
    s.home.fail = true;
    return s;
  })());
  await page.goto('/');
  const main = page.getByRole('main');
  await expect(main).toContainText('Cannot load what changed');
  await expect(main).toContainText('Cannot read health');
  await expect(main).not.toContainText('CPU');
  await expect(main.locator('[data-outcome]')).toHaveCount(0);
});
