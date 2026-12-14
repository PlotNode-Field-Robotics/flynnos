import { expect, test } from './fixtures';
import { LINK, addVirtualAuthenticator, mockApi, newDevices, newState } from './mockapi';

// Approving a waiting device asks for a passkey check (the owner step-up,
// FT-747). Chromium's virtual authenticator answers it; the mock plans and
// applies only the accept. Synthetic data only.
test.use({ baseURL: 'http://localhost:4173' });

async function enrolled(page: import('@playwright/test').Page, devices = newDevices()) {
  await addVirtualAuthenticator(page);
  const state = await mockApi(page, newState({ devices }));
  await page.goto(`/enrol#${LINK}`);
  await page.getByLabel('Name this device').fill('Synthetic test phone');
  await page.getByRole('button', { name: 'Make the passkey' }).click();
  await expect(page.getByRole('heading', { name: 'Home' })).toBeVisible();
  await page.goto('/devices?d=DV-4');
  await expect(page.getByTestId('waiting')).toBeVisible();
  return state;
}

test('approving a waiting device asks for a passkey check and turns it ready without a reload', async ({ page }) => {
  const state = await enrolled(page);
  await expect(page.getByTestId('approve')).toContainText('full admin rights');
  await page.getByRole('button', { name: 'Approve' }).click();
  await expect(page.getByTestId('approved')).toContainText('Approved');
  await expect(page.locator('[data-device="DV-4"] [data-how]')).not.toHaveText('Waiting for your yes');
  await expect(page.getByTestId('waiting')).toHaveCount(0);
  expect(state.ownerApplied).toEqual([{ op: 'accept_device', id: 'DV-4', expected_version: 'v:1' }]);
  expect(state.commands).toEqual([]);
});

test('a cancelled passkey check says so calmly and changes nothing', async ({ page }) => {
  const state = await enrolled(page);
  await page.evaluate(() => {
    navigator.credentials.get = () => Promise.reject(new DOMException('no', 'NotAllowedError'));
  });
  await page.getByRole('button', { name: 'Approve' }).click();
  await expect(page.getByTestId('approve-note')).toContainText('Nothing changed');
  await expect(page.getByTestId('waiting')).toBeVisible();
  expect(state.ownerApplied).toEqual([]);
});

test('a device with a name already on the list asks which it is, and a replace names both', async ({ page }) => {
  const devices = newDevices() as { devices: { says_about_itself?: { name: string } }[] };
  devices.devices.find((d) => d.says_about_itself)!.says_about_itself!.name = 'Bench';
  const state = await enrolled(page, devices as unknown as Record<string, unknown>);
  const go = page.getByRole('button', { name: 'Approve' });
  await expect(go).toBeDisabled();
  await page.getByLabel('It is another device').check();
  await expect(page.getByTestId('rename')).toContainText('another name first');
  await expect(go).toBeDisabled();
  await page.getByLabel('It is bench, set up again').check();
  // old and new side by side, and a plain warning that the fingerprint differs
  await expect(page.getByTestId('compare')).toContainText('192.0.2.10');
  await expect(page.getByTestId('compare')).toContainText('192.0.2.30');
  await expect(page.getByTestId('print-differs')).toContainText('normal after a wipe');
  await go.click();
  await expect(page.getByTestId('approved')).toContainText('Approved');
  expect(state.ownerApplied).toEqual([{ op: 'accept_device', id: 'DV-4', expected_version: 'v:1', replaces: 'DV-1', replaces_version: 'v:2' }]);
  await expect(page.locator('[data-device="DV-4"]')).toHaveCount(0);
});

test('a device that changed since it was shown is not approved, and the page shows the new facts', async ({ page }) => {
  const state = await enrolled(page);
  // the device rewrites itself after the page was read
  const w = (state.devices as { devices: { id: string; v: string }[] }).devices.find((d) => d.id === 'DV-4')!;
  w.v = 'v:2';
  await page.getByRole('button', { name: 'Approve' }).click();
  await expect(page.getByTestId('approve-note')).toContainText('changed');
  await expect(page.getByTestId('waiting')).toBeVisible();
  expect(state.ownerApplied).toEqual([]);
});
