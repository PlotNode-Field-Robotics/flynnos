import { expect, openShell, test } from './fixtures';
import { newDevices } from './mockapi';

// Devices (/devices) against a mocked /api/v1/devices. All data is synthetic.

test('the list shows up, off, checking and waiting, and off is not an alarm', async ({ page }) => {
  const state = await openShell(page, '/devices');
  const list = page.getByTestId('list');
  await expect(list.locator('[data-device="DV-1"] [data-how]')).toHaveText('Up');
  await expect(list.locator('[data-device="DV-2"] [data-how]')).toHaveText('Off');
  await expect(list.locator('[data-device="DV-3"] [data-how]')).toHaveText('Checking');
  await expect(list.locator('[data-device="DV-5"] [data-how]')).toHaveText('Unknown');
  await expect(list.locator('[data-device="DV-4"] [data-how]')).toHaveText('Waiting for your yes');
  await expect(list.locator('[data-device="DV-1"]')).toContainText('Test bench for the pump board');
  // off is drawn in the quiet colour, not the colour of a fault
  const off = await list.locator('[data-device="DV-2"] [data-how]').evaluate((e) => getComputedStyle(e).color);
  const down = await page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue('--down').trim());
  expect(down).not.toBe('');
  expect(off).not.toBe(down);
  expect(state.calls.filter((c) => c.includes('/devices'))).toEqual(['GET /devices']);
});

test('an open device shows its notes as safe markdown, its ways in and its recent commands', async ({ page }) => {
  await openShell(page, '/devices?d=DV-1');
  const pane = page.getByTestId('pane');
  await expect(pane.getByRole('heading', { level: 2 })).toContainText('bench');
  await expect(pane.getByTestId('notes').locator('li')).toHaveCount(2);
  await expect(pane.getByTestId('notes').locator('b')).toHaveCount(0);
  await expect(pane.getByTestId('ways')).toContainText('claude@192.0.2.10');
  await expect(pane.getByTestId('last-used')).toContainText('1 hour ago');
  const jobs = pane.getByTestId('jobs').locator('li');
  await expect(jobs).toHaveCount(2);
  await expect(jobs.nth(0)).toContainText('Check the disk');
  await expect(jobs.nth(0)).toContainText('desk-a');
  await expect(jobs.nth(1)).toContainText('ended with code 2');
  // the command text is folded away until asked for
  await expect(jobs.nth(0).locator('pre')).toBeHidden();
  await jobs.nth(0).getByText('Command').click();
  await expect(jobs.nth(0).locator('pre')).toHaveText('df -h');
});

test('a device that waits stands out, says what to do, and its own words are only text', async ({ page }) => {
  await openShell(page, '/devices?d=DV-4');
  const w = page.getByTestId('waiting');
  await expect(w).toContainText('waits for your yes');
  await expect(w).toContainText('telling Claude yes in a chat');
  await expect(page.getByTestId('pane')).toContainText('Test <b>rig</b>');
  await expect(page.getByTestId('pane').locator('b')).toHaveCount(0);
});

test('a device that is off has no jobs and says so; an empty list says there are none', async ({ page }) => {
  await openShell(page, '/devices?d=DV-2');
  await expect(page.getByTestId('no-jobs')).toBeVisible();
  await expect(page.getByTestId('pane')).toContainText('claude@192.0.2.20:8022');
});

test('with no devices it says so, and a failed first read shows no data', async ({ page }) => {
  await openShell(page, '/devices', { devices: { at_ms: 1, reach: true, devices: [] } });
  await expect(page.getByTestId('empty')).toBeVisible();
});

test('a failed read shows the failure and nothing else', async ({ page }) => {
  await openShell(page, '/devices', { devicesStatus: 500, devices: newDevices() });
  await expect(page.getByRole('alert')).toContainText('Cannot load your devices');
  await expect(page.locator('[data-device]')).toHaveCount(0);
});

test('the side menu has a Devices entry that opens it', async ({ page }) => {
  await openShell(page, '/more');
  await page.getByRole('button', { name: /Devices/ }).first().click();
  await expect(page).toHaveURL(/\/devices$/);
  await expect(page.getByRole('heading', { name: 'Devices', level: 1 })).toBeVisible();
});
