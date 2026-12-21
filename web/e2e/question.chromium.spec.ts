import { expect, test } from './fixtures';
import { LINK, addVirtualAuthenticator, mockApi, newState } from './mockapi';

// Answering a question asks for a passkey check (the owner step-up, FT-1262).
// Chromium's virtual authenticator answers it; the mock plans and applies only
// an answer that is one of the question's own choices. Synthetic data only.
test.use({ baseURL: 'http://localhost:4173' });

async function enrolled(page: import('@playwright/test').Page) {
  await addVirtualAuthenticator(page);
  const state = await mockApi(page, newState());
  await page.goto(`/enrol#${LINK}`);
  await page.getByLabel('Name this device').fill('Synthetic test phone');
  await page.getByRole('button', { name: 'Make the passkey' }).click();
  await expect(page.getByRole('heading', { name: 'Home' })).toBeVisible();
  await page.goto('/i/FT-25');
  await expect(page.getByTestId('question-card')).toBeVisible();
  return state;
}

test('pick a choice, answer with the passkey: the answered state says it was you', async ({ page }) => {
  const state = await enrolled(page);
  const card = page.getByTestId('question-card');
  await card.getByRole('button', { name: 'Pick →' }).first().click();
  await expect(card.getByTestId('your-pick')).toHaveText('Your answer: Pair the synthetic battery locally');
  await card.getByTestId('answer-passkey').click();
  await expect(card.getByTestId('answer-given')).toHaveText('Pair the synthetic battery locally');
  await expect(card.getByTestId('answer-note')).toHaveText('Answered by you, with your passkey.');
  await expect(card).toHaveAttribute('data-state', 'answered');
  expect(state.calls).toContain('POST /owner/begin');
  expect(state.calls).toContain('POST /owner/finish');
  expect(state.ownerApplied).toEqual([{ op: 'answer', id: 'FT-25', expected_version: 'v:4', answer: 'Pair the synthetic battery locally' }]);
  // the plain command route was never used
  expect(state.commands).toEqual([]);
  // the page now holds the answer as a field
  await expect(page.getByTestId('fields').locator('[data-field="answer"]')).toHaveText('Pair the synthetic battery locally');
});

test('a cancelled passkey check says so and answers nothing', async ({ page }) => {
  const state = await enrolled(page);
  await page.evaluate(() => {
    navigator.credentials.get = () => Promise.reject(new DOMException('no', 'NotAllowedError'));
  });
  const card = page.getByTestId('question-card');
  await card.getByRole('button', { name: 'Pick →' }).nth(1).click();
  await card.getByTestId('answer-passkey').click();
  await expect(card.getByTestId('answer-note')).toContainText('Nothing changed');
  await expect(card.getByTestId('answer-passkey')).toBeEnabled();
  expect(state.ownerApplied).toEqual([]);
});

test('a session without passkey sign-in gets a plain message and nothing is answered', async ({ page }) => {
  const state = await enrolled(page);
  await page.route('**/api/v1/owner/begin', (r) => r.fulfill({ status: 403, json: { error: 'reauth_required' } }), { times: 1 });
  const card = page.getByTestId('question-card');
  await card.getByRole('button', { name: 'Pick →' }).first().click();
  await card.getByTestId('answer-passkey').click();
  await expect(card.getByTestId('answer-note')).toContainText('not opened with a passkey');
  await expect(card.getByTestId('answer-note')).toContainText('Nothing was answered');
  expect(state.ownerApplied).toEqual([]);
});

test('a question that changed since it was shown is not answered', async ({ page }) => {
  const state = await enrolled(page);
  (state.detail['FT-25'] as { v: string }).v = 'v:5';
  const card = page.getByTestId('question-card');
  await card.getByRole('button', { name: 'Pick →' }).first().click();
  await card.getByTestId('answer-passkey').click();
  await expect(card.getByTestId('answer-note')).toContainText('changed since you opened it');
  expect(state.ownerApplied).toEqual([]);
});
