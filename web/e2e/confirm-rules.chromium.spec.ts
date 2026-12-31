import { expect, test } from './fixtures';
import { LINK, addVirtualAuthenticator, mockApi, newState, type MockState } from './mockapi';

// Confirming or rejecting a proposed rule with a passkey (FT-483), on its page
// and from "Rules waiting for you" on Home. Runs at 1440 and 390 px. Made-up
// rules only.
test.use({ baseURL: 'http://localhost:4173' });

const rule = (n: number) => ({
  kind: 'rule',
  id: `RL-${900 + n}`,
  v: 'v:1',
  text: `Synthetic rule ${n}: keep the made-up lamp off. Replaces RL-90${n + 5}.`,
  fields: [
    { name: 'code', value: `ZZ-00${n}` },
    { name: 'decisions', value: 'F-900.1' },
    { name: 'goes_live', value: 'on_switch' },
    { name: 'applies_to', value: 'op:close' },
  ],
  replaces: [{ id: `RL-90${n + 5}`, state: 'live', text: `Older synthetic rule ${n}.` }],
  rejectable: true,
});

async function enrolled(page: import('@playwright/test').Page): Promise<MockState> {
  await addVirtualAuthenticator(page);
  const state = await mockApi(page, newState());
  const rules = [1, 2, 3].map(rule);
  for (const r of rules) {
    state.detail[r.id] = { ...(state.detail['FT-25'] as object), id: r.id, kind: 'rule', title: r.text, fields: [], claim: null, proposal: r } as never;
    (state.detail[r.id] as { v: string }).v = 'v:1';
  }
  state.home.digest = { ...state.home.digest, proposals: { total: 3, rules, procedures: [] } };
  await page.goto(`/enrol#${LINK}`);
  await page.getByLabel('Name this device').fill('Synthetic test phone');
  await page.getByRole('button', { name: 'Make the passkey' }).click();
  await expect(page.getByRole('heading', { name: 'Home' })).toBeVisible();
  return state;
}

const op = (n: number) => ({ op: 'confirm', id: `RL-${900 + n}`, expected_version: 'v:1' });

test('three rules are confirmed on one check, at the versions shown', async ({ page }) => {
  const state = await enrolled(page);
  const list = page.locator('section.rules');
  await expect(list).toContainText('Synthetic rule 2: keep the made-up lamp off.');
  await expect(list).toContainText('Older synthetic rule 2.');
  for (const n of [1, 2, 3]) await list.getByRole('checkbox', { name: `Confirm RL-90${n}` }).check();
  await list.getByRole('button', { name: 'Confirm 3 with Face ID / Touch ID' }).click();
  await expect(list).toHaveCount(0);
  // FT-483: nothing was retired; each still-live rule is named with a link
  await expect(page.getByTestId('still-live')).toHaveCount(3);
  // these take effect at the switch-over, so no link to retire yet
  await expect(page.getByTestId('still-live').first()).toContainText('RL-901 takes effect at the switch-over. Retire RL-906 after that.');
  expect(state.ownerApplied).toEqual([op(1), op(2), op(3)]);
  expect(state.calls.filter((c) => c === 'POST /owner/finish')).toHaveLength(1);
  expect(state.commands).toEqual([]);
  expect(await page.evaluate(() => document.documentElement.scrollWidth - innerWidth)).toBeLessThanOrEqual(0);
});

test('the page of a proposed rule shows it in full and confirms it', async ({ page }) => {
  const state = await enrolled(page);
  await page.goto('/i/RL-901');
  const card = page.getByTestId('proposal');
  await expect(card.getByTestId('proposal-text')).toHaveText(rule(1).text);
  await expect(card).toContainText('Older synthetic rule 1.');
  // every field the yes covers, one the page has no name for too
  const fields = card.getByTestId('proposal-fields');
  for (const s of ['ZZ-001', 'F-900.1', 'at the switch, not on your yes', 'applies to', 'op:close']) await expect(fields).toContainText(s);
  await expect(card.getByRole('heading', { name: 'It says it replaces' })).toBeVisible();
  await expect(card).toContainText('Your yes does not retire RL-906. It stays live beside this one.');
  await card.getByRole('button', { name: 'Confirm with Face ID / Touch ID' }).click();
  await expect(card).toHaveCount(0);
  expect(state.ownerApplied).toEqual([op(1)]);
});

test('reject voids the proposal, behind the passkey', async ({ page }) => {
  const state = await enrolled(page);
  await page.goto('/i/RL-902');
  await page.getByTestId('proposal').getByRole('button', { name: 'Reject with Face ID / Touch ID' }).click();
  await expect(page.getByTestId('proposal')).toHaveCount(0);
  expect(state.ownerApplied).toEqual([{ op: 'void', id: 'RL-902', expected_version: 'v:1' }]);
});

test('a rule that changed since it was shown is not confirmed', async ({ page }) => {
  const state = await enrolled(page);
  await page.goto('/i/RL-903');
  const card = page.getByTestId('proposal');
  await expect(card).toBeVisible();
  (state.detail['RL-903'] as { v: string }).v = 'v:2';
  await card.getByRole('button', { name: 'Confirm with Face ID / Touch ID' }).click();
  await expect(card).toContainText('Nothing was written');
  expect(state.ownerApplied).toEqual([]);
});

test('a cancelled passkey check writes nothing', async ({ page }) => {
  const state = await enrolled(page);
  await page.goto('/i/RL-901');
  await page.evaluate(() => {
    navigator.credentials.get = () => Promise.reject(new DOMException('no', 'NotAllowedError'));
  });
  const card = page.getByTestId('proposal');
  await card.getByRole('button', { name: 'Confirm with Face ID / Touch ID' }).click();
  await expect(card).toContainText('Nothing changed');
  expect(state.ownerApplied).toEqual([]);
});
