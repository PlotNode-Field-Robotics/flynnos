import { expect, test } from './fixtures';
import { LINK, addVirtualAuthenticator, mockApi, newState, type MockState } from './mockapi';

// Retiring a live rule with a passkey (FT-483), on its page. Runs at 1440 and
// 390 px. Made-up rules only.
test.use({ baseURL: 'http://localhost:4173' });

const retire = (over: object = {}) => ({
  v: 'v:1',
  safety: false,
  scope: 'all',
  by: 'RL-902',
  rules: [{ id: 'RL-902', text: 'Synthetic newer rule. Replaces RL-901.', strength: 'must', scope: 'code', by: 'desk-a', confirmed: true }],
  decisions: [{ id: 'F-900', title: 'Synthetic decision', by: 'desk-a' }],
  ...over,
});

async function enrolled(page: import('@playwright/test').Page, extra: Record<string, object>): Promise<MockState> {
  await addVirtualAuthenticator(page);
  const state = await mockApi(page, newState());
  for (const [id, more] of Object.entries(extra)) {
    state.detail[id] = { ...(state.detail['FT-25'] as object), id, kind: 'rule', title: `Synthetic rule ${id}`, fields: [], claim: null, v: 'v:1', ...more } as never;
  }
  await page.goto(`/enrol#${LINK}`);
  await page.getByLabel('Name this device').fill('Synthetic test phone');
  await page.getByRole('button', { name: 'Make the passkey' }).click();
  await expect(page.getByRole('heading', { name: 'Home' })).toBeVisible();
  return state;
}

const op = (by: string) => ({ op: 'retire', id: 'RL-901', expected_version: 'v:1', by });
const overflow = () => document.documentElement.scrollWidth - innerWidth;

test('a live rule is retired on one check, the replacement pre-filled', async ({ page }) => {
  const state = await enrolled(page, { 'RL-901': { retire: retire() } });
  await page.goto('/i/RL-901');
  const card = page.getByTestId('retire');
  await card.getByRole('button', { name: 'Retire this rule' }).click();
  await expect(card).toContainText('Agents stop following it. The text stays on record.');
  await expect(card.getByLabel('What replaces it')).toHaveValue('RL-902');
  await expect(card.getByTestId('retire-by-text')).toContainText('Synthetic newer rule.');
  await expect(card.getByTestId('retire-by-label')).toContainText('Live rule, must, scope "code". Written by desk-a, confirmed by you.');
  expect(await page.evaluate(overflow)).toBeLessThanOrEqual(0);
  await card.getByRole('button', { name: 'Retire with Face ID / Touch ID' }).click();
  await expect(card).toHaveCount(0);
  expect(state.ownerApplied).toEqual([op('RL-902')]);
  expect(state.commands).toEqual([]);
});

test('a safety rule asks once more, and a new choice asks again', async ({ page }) => {
  const state = await enrolled(page, { 'RL-901': { retire: retire({ safety: true, by: null }) } });
  await page.goto('/i/RL-901');
  const card = page.getByTestId('retire');
  await card.getByRole('button', { name: 'Retire this rule' }).click();
  const next = card.getByRole('button', { name: 'Continue' });
  await expect(next).toBeDisabled();
  await card.getByLabel('What replaces it').selectOption('F-900');
  await next.click();
  await expect(card).toContainText('This is a safety rule.');
  expect(state.calls).not.toContain('POST /owner/begin');
  await card.getByLabel('What replaces it').selectOption('RL-902');
  await expect(card).not.toContainText('This is a safety rule.');
  await expect(card).toContainText('RL-902 is weaker: it is a "must" rule, not a safety rule.');
  await expect(card).toContainText('RL-902 is narrower');
  await next.click();
  await card.getByRole('button', { name: 'Retire the safety rule with Face ID / Touch ID' }).click();
  await expect(card).toHaveCount(0);
  expect(state.ownerApplied).toEqual([op('RL-902')]);
});

test('a changed rule and a cancelled check write nothing', async ({ page }) => {
  const state = await enrolled(page, { 'RL-901': { retire: retire() } });
  await page.goto('/i/RL-901');
  const card = page.getByTestId('retire');
  await card.getByRole('button', { name: 'Retire this rule' }).click();
  (state.detail['RL-901'] as unknown as { retire: { v: string } }).retire.v = 'v:2';
  await card.getByRole('button', { name: 'Retire with Face ID / Touch ID' }).click();
  await expect(card).toContainText('Nothing was written');
  await card.getByRole('button', { name: 'I have read the new text' }).click();
  await page.evaluate(() => {
    navigator.credentials.get = () => Promise.reject(new DOMException('no', 'NotAllowedError'));
  });
  await card.getByRole('button', { name: 'Retire with Face ID / Touch ID' }).click();
  await expect(card).toContainText('Nothing changed');
  expect(state.ownerApplied).toEqual([]);
});

test('after a confirm the page says what is still live and links to retiring it', async ({ page }) => {
  const state = await enrolled(page, {
    'RL-901': { retire: retire() },
    'RL-902': { replaces_live: { ids: ['RL-901'], in_effect: true } },
  });
  await page.goto('/i/RL-902');
  const still = page.getByTestId('still-live');
  await expect(still).toContainText('RL-902 says it replaces RL-901, which is still live.');
  await still.getByRole('link', { name: 'Retire RL-901' }).click();
  await expect(page.getByTestId('retire')).toBeVisible();
  expect(state.ownerApplied).toEqual([]);
});
