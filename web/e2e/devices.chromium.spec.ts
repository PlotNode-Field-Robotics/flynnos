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

test('a waiting screen shows its TLS fingerprint and that it runs no commands', async ({ page }) => {
  const devices = newDevices() as { devices: { says_about_itself?: Record<string, unknown> }[] };
  const pin = '0123456789abcdef'.repeat(4);
  Object.assign(devices.devices.find((d) => d.says_about_itself)!.says_about_itself!, {
    reach: 'screen', screen_pin: pin, ha_entity: 'media_player.synthetic_tv', host_key_fingerprints: [], login: '',
  });
  const state = await enrolled(page, devices as unknown as Record<string, unknown>);
  await expect(page.getByTestId('new-screen')).toBeVisible();
  await expect(page.getByTestId('waiting')).toContainText('Claude cannot approve a screen');
  await expect(page.getByTestId('waiting')).not.toContainText('telling Claude yes');
  await expect(page.getByTestId('new-pin')).toHaveText(pin);
  await expect(page.getByTestId('new-print')).toHaveCount(0);
  await expect(page.getByTestId('approve')).toContainText('runs no commands');
  await expect(page.getByTestId('approve')).not.toContainText('full admin rights');
  await page.getByRole('button', { name: 'Approve' }).click();
  await expect(page.getByTestId('approved')).toContainText('Approved');
  await expect(page.getByTestId('screen')).toContainText('runs no commands');
  await expect(page.getByTestId('approved')).toContainText('show things');
  await expect(page.getByTestId('ways')).toContainText(pin);
  await expect(page.getByTestId('ways')).toContainText('192.0.2.30');
  await expect(page.getByTestId('ways')).not.toContainText('claude@');
  await expect(page.locator('[data-device="DV-4"] [data-how]')).toHaveText('Screen');
  expect(state.ownerApplied).toEqual([{ op: 'accept_device', id: 'DV-4', expected_version: 'v:1' }]);
});

test('a screen with the name of an SSH device is not offered as that device set up again', async ({ page }) => {
  const devices = newDevices() as { devices: { says_about_itself?: Record<string, unknown> }[] };
  Object.assign(devices.devices.find((d) => d.says_about_itself)!.says_about_itself!, {
    name: 'Bench', reach: 'screen', screen_pin: 'ab'.repeat(32), ha_entity: 'media_player.synthetic_tv', host_key_fingerprints: [], login: '',
  });
  const state = await enrolled(page, devices as unknown as Record<string, unknown>);
  await expect(page.getByTestId('reach-differs')).toContainText('over SSH');
  await expect(page.getByLabel('It is bench, set up again')).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Approve' })).toBeDisabled();
  expect(state.ownerApplied).toEqual([]);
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

type Mock = { devices: { id: string; says_about_itself?: { name: string; host_key_fingerprints: string[] } }[] };
const BENCH_PRINT = 'SHA256:SyntheticBenchPrintAAAAAAAAAAAAAAAAAAAAAAAAA';

test('the fingerprint warning shows when the set differs at all, an extra key included', async ({ page }) => {
  const devices = newDevices() as unknown as Mock;
  const w = devices.devices.find((d) => d.says_about_itself)!.says_about_itself!;
  w.name = 'bench';
  // the real key, and one of its own beside it
  w.host_key_fingerprints = [BENCH_PRINT, 'SHA256:SyntheticExtraPrintCCCCCCCCCCCCCCCCCCCCCCCCCC'];
  await enrolled(page, devices as unknown as Record<string, unknown>);
  await page.getByLabel('It is bench, set up again').check();
  await expect(page.getByTestId('print-differs')).toBeVisible();
});

test('the same fingerprint set shows no warning', async ({ page }) => {
  const devices = newDevices() as unknown as Mock;
  const w = devices.devices.find((d) => d.says_about_itself)!.says_about_itself!;
  w.name = 'bench';
  w.host_key_fingerprints = [BENCH_PRINT];
  await enrolled(page, devices as unknown as Record<string, unknown>);
  await page.getByLabel('It is bench, set up again').check();
  await expect(page.getByTestId('compare')).toBeVisible();
  await expect(page.getByTestId('print-differs')).toHaveCount(0);
});

test('two waiting devices with one name are said to be so', async ({ page }) => {
  const devices = newDevices() as unknown as Mock;
  const list = devices.devices;
  const w = list.find((d) => d.says_about_itself)!;
  w.says_about_itself!.name = 'rig';
  list.push({ ...structuredClone(w), id: 'DV-9', says_about_itself: { ...w.says_about_itself!, name: ' RIG ' } });
  await enrolled(page, devices as unknown as Record<string, unknown>);
  await expect(page.getByTestId('twins')).toContainText('DV-9 is also waiting');
});
