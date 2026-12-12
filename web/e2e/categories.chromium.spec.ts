import { expect, test } from './fixtures';
import { CATEGORIES, LINK, addVirtualAuthenticator, mockApi, newState } from './mockapi';

// Adding, hiding and showing an area asks for a passkey check (the owner
// step-up, FT-685). Chromium's virtual authenticator answers it; the mock
// checks the WebAuthn data the browser really made.
test.use({ baseURL: 'http://localhost:4173' });

async function enrolled(page: import('@playwright/test').Page) {
  await addVirtualAuthenticator(page);
  const state = await mockApi(page, newState({ categories: CATEGORIES() }));
  await page.goto(`/enrol#${LINK}`);
  await page.getByLabel('Name this device').fill('Synthetic test phone');
  await page.getByRole('button', { name: 'Make the passkey' }).click();
  await expect(page.getByRole('heading', { name: 'Home' })).toBeVisible();
  await page.goto('/categories');
  await expect(page.locator('[data-category="home"]')).toBeVisible();
  return state;
}

test('an area is added, hidden and shown again with a passkey check each, never by the plain route', async ({ page }) => {
  const state = await enrolled(page);
  const note = page.locator('[data-categories-note]');
  await page.getByRole('button', { name: 'Add area' }).click();
  await page.getByLabel('Area name').fill('Research & Development');
  await expect(page.locator('[data-category-code]')).toHaveText('Code: research-development');
  await page.getByRole('button', { name: 'Add with Face ID' }).click();
  await expect(note).toContainText('Area “Research & Development” added');
  await expect(page.locator('[data-area="research-development"]')).toBeVisible();

  // hiding an area asks first, and says what goes with it
  await page.getByRole('button', { name: 'Hide Home' }).click();
  const ask = page.getByRole('group', { name: 'Hide Home' });
  await expect(ask).toContainText('and its 2 sub-categories');
  await ask.getByRole('button', { name: 'Hide with Face ID' }).click();
  await expect(note).toContainText('“Home” is hidden');
  await expect(page.locator('[data-area="home"]')).toHaveCount(0);

  await page.getByText(/^Hidden \(/).click();
  await page.getByRole('button', { name: 'Show Home again' }).click();
  await expect(note).toContainText('“Home” is back');
  // the area alone: what was under it is shown one by one
  await expect(page.locator('[data-area="home"]')).toBeVisible();
  await expect(page.locator('[data-area="home"] [data-category="home.garden"]')).toHaveCount(0);

  expect(state.ownerApplied).toEqual([
    { op: 'add_category', code: 'research-development', label: 'Research & Development' },
    { op: 'archive_category', code: 'home' },
    { op: 'unarchive_category', code: 'home' },
  ]);
  expect(state.commands).toEqual([]);
});
