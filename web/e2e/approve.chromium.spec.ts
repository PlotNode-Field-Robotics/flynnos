import { expect, test } from './fixtures';
import { APPROVAL_ID, LINK, addVirtualAuthenticator, approvalRecord, mockApi } from './mockapi';

// The physical OK page's Face ID step against Chromium's virtual
// authenticator (a DevTools feature: Chromium projects only). The mock checks
// the WebAuthn client data the browser really produced: approve signs the
// approve challenge, deny the deny challenge, never the other.
test.use({ baseURL: 'http://localhost:4173' });

const PAGE = `/approve/${APPROVAL_ID}`;

async function enrolled(page: import('@playwright/test').Page) {
  const creds = await addVirtualAuthenticator(page);
  const state = await mockApi(page);
  await page.goto(`/enrol#${LINK}`);
  await page.getByLabel('Name this device').fill('Synthetic test phone');
  await page.getByRole('button', { name: 'Make the passkey' }).click();
  await expect(page.getByRole('heading', { name: 'Home' })).toBeVisible();
  state.approvals.record = approvalRecord();
  state.approvals.allow = await creds();
  return state;
}

test('approve signs the approve challenge with the session\'s own passkey', async ({ page }) => {
  const state = await enrolled(page);
  await page.goto(PAGE);
  await expect(page.getByRole('region', { name: 'What will run' }).getByLabel('new value 20')).toBeVisible();
  await page.getByRole('button', { name: 'Approve with Face ID' }).click();
  await expect(page.getByRole('heading', { name: 'Approved' })).toBeVisible();
  await expect(page.getByRole('status')).toContainText('exactly this plan');
  // no executor exists yet: the page never says the change will run
  await expect(page.getByRole('status')).toContainText('Nothing has been sent to the device');
  await expect(page.getByRole('status')).not.toContainText('may now run');
  expect(state.approvals.decided).toEqual([{ which: 'approve', ok: true, why: '' }]);
  const body = state.bodies.find((b) => b.includes('"assertion"')) ?? '';
  expect(body).toContain(`"challenge_id":"${APPROVAL_ID}"`);
});

test('deny signs the deny challenge, and nothing will run', async ({ page }) => {
  const state = await enrolled(page);
  await page.goto(PAGE);
  await page.getByRole('button', { name: 'Deny with Face ID' }).click();
  await expect(page.getByRole('heading', { name: 'Denied' })).toBeVisible();
  await expect(page.getByRole('status')).toContainText('Nothing will run');
  expect(state.approvals.decided).toEqual([{ which: 'deny', ok: true, why: '' }]);
});

test('a refused answer leaves the request open and says so plainly', async ({ page }) => {
  const state = await enrolled(page);
  await page.goto(PAGE);
  // the server hands out other challenges than the page signed: refused
  await expect(page.getByRole('button', { name: 'Approve with Face ID' })).toBeEnabled();
  state.approvals.challenge = { approve: 'c3ludGhldGljLW90aGVy', deny: 'c3ludGhldGljLW90aGVy' };
  await page.getByRole('button', { name: 'Approve with Face ID' }).click();
  await expect(page.getByRole('alert')).toContainText('not accepted');
  expect(state.approvals.decided).toEqual([{ which: 'approve', ok: false, why: 'wrong_challenge' }]);
  await expect(page.getByRole('button', { name: 'Approve with Face ID' })).toBeEnabled();
});
