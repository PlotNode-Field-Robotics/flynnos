import { expect, openShell, test } from './fixtures';
import { mockApi, newState } from './mockapi';

// The Home widgets (FT-54): every tile is off until chosen on Settings, the choice
// stays on this device, a tile without a source says so, and values come only
// from the server's answers. Runs at 390 and 1440 px. All data is synthetic.

const NAMES = ['Power', 'ARCADE', 'HA', 'Pi 5', 'S.A.W.', 'Media server', 'Portal health'];
const ALL = ['power', 'arcade', 'ha', 'pi5', 'saw', 'media', 'portal'];

const turnOn = (page: import('@playwright/test').Page, ids: string[]) =>
  page.addInitScript((on) => localStorage.setItem('flynnos.widgets', JSON.stringify({ v: 1, on })), ids);

test('nothing is on by default: Home shows no tile and says how to choose', async ({ page }) => {
  await openShell(page);
  await expect(page.locator('[data-widget]')).toHaveCount(0);
  await expect(page.getByText('No tiles are on.')).toBeVisible();
  await page.getByRole('button', { name: 'Choose tiles' }).click();
  await expect(page).toHaveURL(/\/settings$/);
  await expect(page.getByRole('heading', { name: 'Home tiles' })).toBeVisible();
});

test('Settings lists the named tiles, all off, each switch big enough to touch', async ({ page }) => {
  await openShell(page, '/settings');
  for (const name of NAMES) {
    const sw = page.getByRole('checkbox', { name: new RegExp(`^${name.replace('.', '\\.')}`) });
    await expect(sw).not.toBeChecked();
    const box = await sw.locator('xpath=ancestor::label').boundingBox();
    expect(box?.height ?? 0).toBeGreaterThanOrEqual(44);
  }
});

test('turning a tile on shows it on Home, survives a reload, and off removes it', async ({ page }) => {
  await openShell(page, '/settings');
  await page.getByRole('checkbox', { name: /^ARCADE/ }).check();
  await page.getByRole('checkbox', { name: /^Portal health/ }).check();
  expect(await page.evaluate(() => localStorage.getItem('flynnos.widgets'))).toContain('arcade');
  await page.goto('/');
  const arcade = page.locator('[data-widget="arcade"]');
  await expect(arcade).toContainText('ARCADE');
  await expect(arcade).toContainText('Up');
  await expect(arcade).toHaveAttribute('data-state', 'fresh');
  await expect(page.locator('[data-widget="portal"]')).toContainText('Answering');
  await expect(page.locator('[data-widget="power"]')).toHaveCount(0);
  await page.reload();
  await expect(page.locator('[data-widget="arcade"]')).toBeVisible();
  await page.goto('/settings');
  await page.getByRole('checkbox', { name: /^ARCADE/ }).uncheck();
  await page.goto('/');
  await expect(page.locator('[data-widget="arcade"]')).toHaveCount(0);
  await expect(page.locator('[data-widget="portal"]')).toBeVisible();
});

test('a tile with no source says Not set up and shows no number', async ({ page }) => {
  await turnOn(page, ['power', 'ha', 'pi5']);
  await openShell(page);
  for (const id of ['power', 'ha', 'pi5']) {
    const t = page.locator(`[data-widget="${id}"]`);
    await expect(t).toContainText('Not set up');
    // the label ("Pi 5") may hold a digit; the value never does
    await expect(t.locator('.value')).not.toContainText(/\d/);
  }
  await page.goto('/settings');
  await expect(page.getByRole('checkbox', { name: /^Power/ }).locator('xpath=ancestor::label')).toContainText('Not set up');
});

test('a Home Assistant tile and the HA tile use the server values only', async ({ page }) => {
  await turnOn(page, ['power', 'ha', 'saw']);
  await openShell(page, '/', {
    tiles: {
      configured: true,
      source: 'home_assistant',
      provenance: 'outside',
      link: 'up',
      now_ms: 1_760_000_000_000,
      heard_ms: 1_760_000_000_000,
      tiles: [
        {
          id: 'power',
          label: 'Power',
          state: 'fresh',
          age_s: null,
          entities: [{ id: 'sensor.b', label: 'Battery', status: 'ok', state: '77', unit: '%', changed_ms: 1 }],
        },
      ],
    },
  });
  await expect(page.locator('[data-widget="power"]')).toContainText('77');
  await expect(page.locator('[data-widget="ha"]')).toContainText('Up');
  // a tile the server has not set up never borrows a number
  const saw = page.locator('[data-widget="saw"]');
  await expect(saw).toContainText('Not set up');
  await expect(saw.locator('.value')).not.toContainText(/\d/);
});

test('when the server cannot be asked, a tile never says Not set up', async ({ page }) => {
  await turnOn(page, ['power', 'pi5']);
  const state = newState({ signedIn: true });
  state.tilesStatus = 503;
  await mockApi(page, state);
  await page.goto('/');
  await expect(page.getByText('Tiles are not available right now.')).toBeVisible();
  for (const id of ['power', 'pi5']) {
    const t = page.locator(`[data-widget="${id}"]`);
    await expect(t).toContainText('Not available');
    await expect(t).not.toContainText('Not set up');
  }
});

test('ARCADE tile goes grey and says it is old when health cannot be read again', async ({ page }) => {
  await turnOn(page, ['arcade']);
  const state = newState({ signedIn: true });
  await mockApi(page, state);
  await page.goto('/');
  const arcade = page.locator('[data-widget="arcade"]');
  await expect(arcade).toHaveAttribute('data-state', 'fresh');
  state.home.fail = true;
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  await expect(arcade).toHaveAttribute('data-state', 'stale');
  await expect(arcade).toContainText('Old.');
});

test('every tile on: no sideways scroll, nothing leaves the Portal origin', async ({ page }) => {
  const outside: string[] = [];
  const origin = 'http://127.0.0.1:4173';
  page.on('request', (r) => {
    if (r.url().startsWith('http') && !r.url().startsWith(origin)) outside.push(r.url());
  });
  await turnOn(page, ALL);
  await openShell(page);
  await expect(page.locator('[data-widget]')).toHaveCount(ALL.length);
  const wide = await page.evaluate(() => document.documentElement.scrollWidth > document.documentElement.clientWidth);
  expect(wide).toBe(false);
  expect(outside).toEqual([]);
});
