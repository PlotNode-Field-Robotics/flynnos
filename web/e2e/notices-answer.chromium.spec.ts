import { expect, openMenu, test } from './fixtures';
import { LINK, addVirtualAuthenticator, mockApi, newState } from './mockapi';

// FT-2022: a question answered from the waiting list goes through the same
// passkey step-up as on its page (FT-1262). Synthetic data only.
test.use({ baseURL: 'http://localhost:4173' });

test('pick a choice, read it back, send it with the passkey', async ({ page }) => {
  await addVirtualAuthenticator(page);
  const state = await mockApi(page, newState());
  const choice = 'Pair the synthetic battery locally';
  const rows = [{ id: 'FT-25', kind: 'question', title: 'Synthetic question', v: 'v:4', asked: true, choices: [choice, choice] }];
  state.home.digest = { ...state.home.digest, needs_flynn: { total: 1, rows } };
  await page.goto(`/enrol#${LINK}`);
  await page.getByLabel('Name this device').fill('Synthetic test phone');
  await page.getByRole('button', { name: 'Make the passkey' }).click();
  await expect(page.getByRole('heading', { name: 'Home' })).toBeVisible();
  const nav = await openMenu(page);
  await nav.getByRole('button', { name: /Notifications/ }).click();
  const list = page.getByRole('region', { name: 'Notifications' });
  await list.getByRole('button', { name: 'Answer', exact: true }).click();
  // the same text twice is two choices, not a crash
  await list.getByRole('button', { name: choice }).first().click();
  await expect(list.getByTestId('answer-shown')).toHaveText(`Your answer: ${choice}`);
  expect(state.ownerApplied).toEqual([]);
  await list.getByRole('button', { name: 'Send answer' }).click();
  await expect(list).toContainText('Answered.');
  expect(state.ownerApplied).toEqual([{ op: 'answer', id: 'FT-25', expected_version: 'v:4', answer: choice }]);
  expect(state.commands).toEqual([]);
});
