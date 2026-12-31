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

test('a list that cannot be read says so, and offers to try again', async ({ page }) => {
  await openShell(page);
  let down = true;
  await page.route('**/api/v1/assets', (route) => (down ? route.fulfill({ status: 500, json: { error: 'internal' } }) : route.fulfill({ json: answer })));
  await page.goto('/assets');
  const main = page.getByRole('main');
  await expect(main.getByTestId('stale')).toContainText('Cannot load your assets');
  down = false;
  await main.getByRole('button', { name: 'Try again' }).click();
  await expect(main.getByTestId('asset-list')).toBeVisible();
  await expect(main.getByTestId('stale')).toHaveCount(0);
});

test('no assets yet, and a capped list, are said', async ({ page }) => {
  await openShell(page);
  let body: object = { ...answer, total: 0, assets: [] };
  await page.route('**/api/v1/assets', (route) => route.fulfill({ json: body }));
  await page.goto('/assets');
  await expect(page.getByTestId('no-assets')).toHaveText('There are no assets yet.');
  body = { ...answer, total: 60, places_total: 7 };
  await page.reload();
  await expect(page.getByTestId('cut')).toContainText('Showing the newest 50 of 60');
  await expect(page.getByTestId('places-cut')).toContainText('Only 2 of 7 places');
});

test('offline marks the open list out of date, and coming back reads it again', async ({ page, context }) => {
  await openShell(page);
  let reads = 0;
  await page.route('**/api/v1/assets', (route) => {
    reads += 1;
    return route.fulfill({ json: answer });
  });
  await page.goto('/assets');
  const main = page.getByRole('main');
  await expect(main.getByTestId('asset-list')).toBeVisible();
  await expect(main.getByTestId('stale')).toHaveCount(0);
  await context.setOffline(true);
  await expect(main.getByTestId('stale')).toContainText('out of date');
  const before = reads;
  await context.setOffline(false);
  await expect(main.getByTestId('stale')).toHaveCount(0);
  await expect.poll(() => reads).toBeGreaterThan(before);
});

test('three assets in a row without leaving the form; only the fields that fit are asked', async ({ page }) => {
  const state = await openShell(page);
  await page.route('**/api/v1/assets', (route) => route.fulfill({ json: { ...answer, total: 0, assets: [], types: ['tool', 'vehicle'] } }));
  const sent: Record<string, unknown>[][] = [];
  let n = 0;
  await page.route('**/api/v1/command', async (route) => {
    const env = route.request().postDataJSON() as { mode: string; ops?: Record<string, unknown>[] };
    if (env.mode === 'plan') {
      sent.push(env.ops ?? []);
      return route.fulfill({ json: { ok: true, plan_id: `pl-${sent.length}`, preview: [], warnings: [] } });
    }
    n += 1;
    return route.fulfill({ json: { ok: true, receipt: `rc-${n}`, created: [`AS-${n}`] } });
  });
  expect(state.commands).toEqual([]);
  await page.goto('/assets');
  await page.getByRole('button', { name: 'Add asset' }).click();
  const form = page.getByRole('form', { name: 'Add an asset' });

  await expect(form.getByLabel('Licence plate')).toHaveCount(0);
  await form.getByLabel('Type', { exact: true }).selectOption('vehicle');
  await expect(form.getByLabel('Licence plate')).toBeVisible();
  await form.getByLabel('Type', { exact: true }).selectOption('tool');
  await expect(form.getByLabel('Licence plate')).toHaveCount(0);

  for (const i of [1, 2, 3]) {
    await form.getByLabel('Name', { exact: true }).fill(`Synthetic drill ${i}`);
    await form.getByLabel('Price').fill('100');
    await form.getByRole('button', { name: 'Save and add another' }).click();
    await expect(form.getByTestId('asset-saved')).toContainText(`AS-${i}`);
    await expect(form.getByLabel('Name', { exact: true })).toHaveValue('');
    await expect(form.getByLabel('Type', { exact: true })).toHaveValue('tool');
  }
  expect(sent).toHaveLength(3);
  expect(sent[0]).toEqual([
    { op: 'create', kind: 'asset', as: '$asset', fields: { name: 'Synthetic drill 1', type: 'tool', price: { amount: '100.00', currency: 'USD' } } },
  ]);
});
