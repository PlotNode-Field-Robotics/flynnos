import { expect, openShell, test } from './fixtures';

// The Assets screen (FT-2012): the list, its search and filters. All data is
// synthetic.

const row = (n: number, over: Record<string, unknown> = {}) => ({
  id: `AS-${n}`,
  name: `Synthetic thing ${String(n).padStart(2, '0')}`,
  type: n % 2 ? 'tool' : 'appliance',
  lifecycle: 'in_service',
  confirm: n === 3 ? 'unconfirmed' : n === 4 ? 'ignored' : 'confirmed',
  make: 'Synthco',
  model: `M${n}`,
  tags: [],
  place: n === 5 ? 'PL-2' : null,
  picture: null,
  updated: 1_760_000_000_000 + n,
  ...over,
});

const answer = {
  total: 50,
  assets: Array.from({ length: 50 }, (_, i) => row(i + 1)),
  places: [
    { id: 'PL-1', name: 'Synthetic shed', type: 'building', parent: null },
    { id: 'PL-2', name: 'Top shelf', type: 'area', parent: 'PL-1' },
  ],
  types: ['appliance', 'tool', 'tv'],
  lifecycles: ['in_service', 'stored'],
  place_types: ['building', 'area'],
};

test('fifty assets list, search, filter and open', async ({ page }) => {
  await openShell(page);
  await page.route('**/api/v1/assets', (route) => route.fulfill({ json: answer }));
  await page.goto('/assets');
  const main = page.getByRole('main');
  const rows = main.getByTestId('asset-list').getByRole('listitem');
  // the ignored one is left out until asked for
  await expect(rows).toHaveCount(49);
  await expect(main.locator('[data-asset="AS-3"]')).toContainText('Not confirmed');
  await expect(main.locator('[data-asset="AS-5"]')).toContainText('Synthetic shed / Top shelf');

  // a place holds what is in the places inside it
  await main.getByRole('combobox', { name: 'Place' }).selectOption('PL-1');
  await expect(rows).toHaveCount(1);
  await main.getByRole('combobox', { name: 'Place' }).selectOption('');

  await main.getByRole('combobox', { name: 'Confirmed' }).selectOption('ignored');
  await expect(rows).toHaveCount(1);
  await main.getByRole('combobox', { name: 'Confirmed' }).selectOption('');

  await main.getByRole('searchbox', { name: 'Search assets' }).fill('synthco m17');
  await expect(rows).toHaveCount(1);
  await rows.getByRole('link').click();
  await expect(page).toHaveURL(/\/i\/AS-17$/);
});
