import { expect, openMenu, openShell, test } from './fixtures';
import { newState } from './mockapi';

// Ways in that must lead somewhere (FT-1639, FT-1640): Assets to the assets, Home to loops,
// Work and Devices, Back out of a device, and a bell that
// does not say "Nothing waiting" when it could not look. All data is synthetic.

test('Assets leads to the assets, with no excuse in the way', async ({ page }) => {
  await openShell(page, '/');
  const row = { id: 'AS-1', name: 'Synthetic generator', type: 'power', lifecycle: 'in_service', confirm: 'confirmed', make: null, model: null, tags: [], place: null, picture: null, updated: 1_760_000_000_000 };
  await page.route('**/api/v1/assets', (r) => r.fulfill({ json: { total: 1, assets: [row], places: [], types: ['power'], lifecycles: ['in_service'], place_types: [] } }));
  await page.goto('/assets');
  const main = page.getByRole('main');
  await expect(main).not.toContainText('data routes');
  await main.getByRole('link', { name: /Synthetic generator/ }).click();
  await expect(page).toHaveURL(/\/i\/AS-1$/);
});

test('Home leads to open loops, Work and Devices', async ({ page }) => {
  const base = newState();
  const home = structuredClone(base.home);
  home.digest = { ...home.digest, open_loops: { total: 3, rows: [{ id: 'OL-1', text: 'Synthetic open loop' }] } };
  await openShell(page, '/', { home });
  const main = page.getByRole('main');
  await expect(main.getByRole('link', { name: 'OL-1' })).toHaveAttribute('href', '/loops');
  await expect(main.getByRole('link', { name: 'And 2 more' })).toHaveAttribute('href', '/loops');
  await expect(main.getByRole('link', { name: /^Devices:/ })).toHaveAttribute('href', '/devices');
  await expect(main.getByRole('link', { name: 'Checkpoints and open loops' })).toHaveAttribute('href', '/loops');
  await main.getByRole('link', { name: 'Work: who holds what' }).click();
  await expect(page).toHaveURL(/\/work$/);
});

test('after Back to devices or Escape, the browser Back does not reopen the device', async ({ page }) => {
  await openShell(page, '/');
  const main = page.getByRole('main');
  for (const close of ['link', 'escape'] as const) {
    await main.getByRole('link', { name: /^Devices:/ }).click();
    await page.locator('[data-device="DV-1"] a').click();
    await expect(page).toHaveURL(/\/devices\?d=DV-1$/);
    if (close === 'link') await page.getByRole('link', { name: 'Back to devices' }).click();
    else await page.keyboard.press('Escape');
    await expect(page).toHaveURL(/\/devices$/);
    await expect(page.getByTestId('pane')).toHaveCount(0);
    await page.goBack();
    await expect(page).toHaveURL(/\/$/);
  }
});

test('the bell says it could not check, not that nothing waits, when the reads fail', async ({ page }) => {
  const home = structuredClone(newState().home);
  home.fail = true;
  await openShell(page, '/', { home });
  const nav = await openMenu(page);
  await nav.getByRole('button', { name: /Notifications/ }).click();
  const list = page.getByRole('region', { name: 'Notifications' });
  await expect(list).toContainText('Could not check');
  await expect(list).not.toContainText('Nothing waiting');
});
