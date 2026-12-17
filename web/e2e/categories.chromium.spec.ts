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
  await page.getByRole('button', { name: 'Add with passkey' }).click();
  await expect(note).toContainText('Area “Research & Development” added');
  await expect(page.locator('[data-area="research-development"]')).toBeVisible();

  // hiding an area asks first, and says what goes with it
  await page.getByRole('button', { name: 'Hide Home' }).click();
  const ask = page.getByRole('group', { name: 'Hide Home' });
  await expect(ask).toContainText('and its 2 sub-categories');
  await ask.getByRole('button', { name: 'Hide with passkey' }).click();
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

test('an area is hidden only with the sub-categories the prompt named: one added since is shown and asked again', async ({ page }) => {
  const state = await enrolled(page);
  const add = (id: string, code: string, label: string) => state.categories!.push({ id, v: 'v:1', code, label, open: 0 });
  // added after the page was read: the prompt already names it
  add('CAT-20', 'home.porch', 'Porch');
  await page.getByRole('button', { name: 'Hide Home' }).click();
  const ask = page.getByRole('group', { name: 'Hide Home' });
  await expect(ask).toContainText('and its 3 sub-categories (Garden, Porch, Roof)');
  // added while the prompt is open: no passkey check and nothing hidden, the new list instead
  add('CAT-21', 'home.yard', 'Yard');
  await ask.getByRole('button', { name: 'Hide with passkey' }).click();
  await expect(page.getByRole('alert')).toContainText('The list changed, so nothing was hidden');
  await expect(ask).toContainText('and its 4 sub-categories (Garden, Porch, Roof, Yard)');
  expect(state.calls.filter((c) => c === 'POST /owner/finish')).toHaveLength(0);
  expect(state.ownerApplied).toEqual([]);
  await ask.getByRole('button', { name: 'Hide with passkey' }).click();
  await expect(page.locator('[data-categories-note]')).toContainText('“Home” is hidden');
  expect(state.ownerApplied).toEqual([{ op: 'archive_category', code: 'home' }]);
});

test('a lost answer after the passkey check is never called nothing written; a refusal keeps its words', async ({ page }) => {
  const state = await enrolled(page);
  state.loseAnswer.add('archive_category');
  await page.getByRole('button', { name: 'Hide Workshop' }).click();
  await page.getByRole('button', { name: 'Hide with passkey' }).click();
  const said = page.locator('[data-categories-problem]');
  await expect(said).toContainText('it is not known if this was done. Look at the list');
  await expect(said).not.toContainText('Nothing');
  // the fresh list shows that it was
  await expect(page.locator('[data-area="shop"]')).toHaveCount(0);
  await expect(page.getByText('Hidden (4)')).toBeVisible();

  // the server says it cannot tell whether the write is stored
  const answer = (status: number, error: string, message: string) =>
    page.route('**/api/v1/owner/finish', (r) => r.fulfill({ status, json: { error, problems: [{ message }] } }), { times: 1 });
  await answer(409, 'unavailable', 'synthetic storage fault');
  await page.getByRole('button', { name: 'Hide Home' }).click();
  await page.getByRole('button', { name: 'Hide with passkey' }).click();
  await expect(said).toContainText('it is not known if this was done');
  // a real refusal
  await answer(409, 'illegal_state', 'a synthetic reason');
  await page.getByRole('button', { name: 'Hide Home' }).click();
  await page.getByRole('button', { name: 'Hide with passkey' }).click();
  await expect(page.getByRole('alert')).toContainText('FlynnOS said no: a synthetic reason. Nothing was changed.');
});
