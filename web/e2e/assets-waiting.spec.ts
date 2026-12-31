import { expect, openShell, test } from './fixtures';

// Home says how many assets wait for a confirm (FT-2012). Data is synthetic.

test('home counts the assets that wait and links to them', async ({ page }) => {
  const row = (id: string, waiting: boolean) => ({ id, name: `Synthetic ${id}`, type: 'tool', lifecycle: 'in_service', confirm: 'unconfirmed', waiting, make: null, model: null, tags: [], place: null, picture: null, updated: 1 });
  await openShell(page);
  await page.route('**/api/v1/assets', (route) =>
    route.fulfill({ json: { total: 3, assets: [row('AS-1', true), row('AS-2', true), row('AS-3', false)], places: [], types: ['tool'], lifecycles: ['in_service'] } }),
  );
  await page.goto('/');
  await page.getByTestId('assets-waiting').getByRole('link', { name: '2 assets wait for your confirm' }).click();
  await expect(page).toHaveURL(/\/assets$/);
});
