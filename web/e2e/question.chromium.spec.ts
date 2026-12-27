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

/** FT-25 without its choices and AI pick, and a question kind whose status is a pick list. */
async function plainQuestion(page: import('@playwright/test').Page) {
  const state = await enrolled(page);
  const d = state.detail['FT-25'] as { fields: { name: string }[] };
  d.fields = d.fields.filter((f) => f.name !== 'choices' && f.name !== 'recommendation');
  const kinds = (state.registry as { kinds: Record<string, unknown>[] }).kinds;
  kinds.push({ ...kinds[0], name: 'question', fields: [{ name: 'status', type: 'select', required: false, options: ['open', 'asked', 'answered', 'dropped'] }] });
  await page.goto('/i/FT-25');
  await expect(page.getByTestId('question-card')).toBeVisible();
  return state;
}

const OWN = 'Neither: wait a week.\nThen ask again.';

test('a question with no choices is answered in your own words, exactly as typed', async ({ page }) => {
  const state = await plainQuestion(page);
  const card = page.getByTestId('question-card');
  await expect(card.getByTestId('answer-passkey')).toBeDisabled();
  await card.getByRole('textbox').fill(OWN);
  await expect(card.getByTestId('your-pick')).toContainText('wait a week.');
  await card.getByTestId('answer-passkey').click();
  await expect(card).toHaveAttribute('data-state', 'answered');
  expect(state.ownerApplied).toEqual([{ op: 'answer', id: 'FT-25', expected_version: 'v:4', answer: OWN }]);
});

test('a question with choices takes your own words too', async ({ page }) => {
  const state = await enrolled(page);
  const card = page.getByTestId('question-card');
  await card.getByRole('button', { name: 'Something else…' }).click();
  await card.getByRole('textbox').fill('A third synthetic way');
  await card.getByTestId('answer-passkey').click();
  await expect(card.getByTestId('answer-given')).toHaveText('A third synthetic way');
  expect(state.ownerApplied).toEqual([{ op: 'answer', id: 'FT-25', expected_version: 'v:4', answer: 'A third synthetic way' }]);
});

test('Status > Answered and Close lead to the answer card and send nothing', async ({ page }) => {
  const state = await plainQuestion(page);
  const card = page.getByTestId('question-card');
  await page.getByTestId('fields').getByRole('button', { name: 'Edit Status' }).click();
  await page.getByTestId('fields').getByRole('combobox', { name: 'Status' }).selectOption('answered');
  await expect(card.getByRole('textbox')).toBeFocused();
  await expect(card.getByTestId('answer-note')).toHaveText('To mark this answered, answer it here. Nothing was sent.');
  await page.getByTestId('close-toggle').click();
  await expect(card.getByTestId('answer-note')).toContainText('To close this question');
  expect(state.commands).toEqual([]);
  expect(state.ownerApplied).toEqual([]);
});

test('Dropped asks for your reason, then closes the question with it', async ({ page }) => {
  const state = await plainQuestion(page);
  await page.getByTestId('fields').getByRole('button', { name: 'Edit Status' }).click();
  await page.getByTestId('fields').getByRole('combobox', { name: 'Status' }).selectOption('dropped');
  const close = page.getByRole('button', { name: 'Close as Dropped' });
  await expect(close).toBeDisabled();
  expect(state.commands).toEqual([]);
  await page.getByRole('textbox', { name: 'Why drop it' }).fill('No longer needed');
  await close.click();
  await expect(page.getByTestId('closed-chip')).toBeVisible();
  const ops = state.commands.filter((c) => c.mode === 'plan').flatMap((c) => c.ops as unknown[]);
  expect(ops).toEqual([{ op: 'close', id: 'FT-25', expected_version: 'v:4', status: 'dropped', reason: 'No longer needed' }]);
});

test('your words stay on the page when the question was closed before they were sent', async ({ page }) => {
  const state = await enrolled(page);
  const card = page.getByTestId('question-card');
  await card.getByRole('button', { name: 'Something else…' }).click();
  await card.getByRole('textbox').fill('A third synthetic way');
  const d = state.detail['FT-25'] as { v: string; closed: unknown };
  d.v = 'v:5';
  d.closed = { t: 0, by: 'claude' };
  await card.getByTestId('answer-passkey').click();
  await expect(page.getByTestId('unsent-words').getByRole('textbox')).toHaveValue('A third synthetic way');
  expect(state.ownerApplied).toEqual([]);
});

test('an answer whose reply was lost, but which landed, is shown as recorded', async ({ page }) => {
  const state = await enrolled(page);
  state.loseAnswer.add('answer');
  const card = page.getByTestId('question-card');
  await card.getByRole('button', { name: 'Something else…' }).click();
  await card.getByRole('textbox').fill('A third synthetic way');
  await card.getByTestId('answer-passkey').click();
  const kept = page.getByTestId('unsent-words');
  await expect(kept.getByRole('heading')).toHaveText('Your words · recorded as the answer');
  await expect(kept).not.toContainText('not sent');
});
