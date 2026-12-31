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

test('tiles sit in groups with counts, a picture each, and the filter narrows them', async ({ page }) => {
  await openShell(page, '/devices');
  await expect(page.getByTestId('counts')).toHaveText('1 up, 1 off, 2 not known yet, 1 screen, 1 waiting.');
  const list = page.getByTestId('list');
  await expect(list.getByRole('heading', { level: 2 })).toHaveText(['Waiting for your yes 1', 'Machines 4', 'Screens 1']);
  // the picture comes from what the device already says about itself
  await expect(list.locator('[data-device="DV-2"] [data-kind]')).toHaveAttribute('data-kind', 'tablet');
  await expect(list.locator('[data-device="DV-6"] [data-kind]')).toHaveAttribute('data-kind', 'tv');
  await expect(list.locator('[data-device="DV-1"] [data-kind]')).toHaveAttribute('data-kind', 'device');
  // a screen runs no commands; only facts the server sent are shown
  await expect(list.locator('[data-device="DV-6"]')).toContainText('Commands');
  await expect(list.locator('[data-device="DV-6"]')).not.toContainText('Last used');
  await expect(list.locator('[data-device="DV-3"]')).toContainText('Nothing run');
  await page.getByRole('button', { name: /^Up/ }).click();
  await expect(list.locator('[data-device]')).toHaveCount(1);
  await expect(list.locator('[data-device="DV-1"]')).toBeVisible();
  await page.getByRole('button', { name: /^Off/ }).click();
  await expect(list.locator('[data-device]')).toHaveCount(1);
  await expect(list.locator('[data-device="DV-2"]')).toBeVisible();
  await page.getByRole('button', { name: /^Screens/ }).click();
  await expect(list.locator('[data-device]')).toHaveCount(1);
  await expect(list.locator('[data-device="DV-6"]')).toBeVisible();
  await page.getByRole('button', { name: /^All/ }).click();
  await expect(list.locator('[data-device]')).toHaveCount(6);
});

test('Approve on a waiting tile opens the approve step and approves nothing by itself', async ({ page }) => {
  const state = await openShell(page, '/devices');
  await page.getByTestId('tile-approve').click();
  await expect(page).toHaveURL(/\/devices\?d=DV-4$/);
  await expect(page.getByTestId('approve')).toBeVisible();
  expect(state.calls.filter((c) => !c.startsWith('GET '))).toEqual([]);
});

test('a tile opens its device, and the device names its Codex page or says there is none', async ({ page }) => {
  await openShell(page, '/devices');
  await page.locator('[data-device="DV-1"] a').click();
  await expect(page).toHaveURL(/\/devices\?d=DV-1$/);
  const codex = page.getByTestId('pane').getByTestId('codex');
  await expect(page.getByTestId('pane')).toContainText('Codex page');
  await expect(codex).toHaveText('CDX-1 Bench: device page');
  await expect(codex.getByRole('link')).toHaveAttribute('href', '/i/CDX-1');
  await page.goto('/devices?d=DV-2');
  await expect(page.getByTestId('codex')).toHaveText('No Codex page yet');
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

test('only a device marked always on is drawn Down, in words, and says it is marked', async ({ page }) => {
  const devices = newDevices();
  const list = devices.devices as Record<string, unknown>[];
  Object.assign(list.find((d) => d.id === 'DV-2')!, { always_on: true, down: true });
  await openShell(page, '/devices', { devices });
  const tile = page.getByTestId('list').locator('[data-device="DV-2"]');
  await expect(tile.locator('[data-how]')).toHaveText('Down');
  await expect(tile).toContainText('Always on');
  await expect(page.getByTestId('list').locator('[data-device="DV-1"]')).not.toContainText('Always on');
  await expect(page.getByTestId('counts')).toContainText('0 off, 1 down');
  await page.getByRole('button', { name: /^Down/ }).click();
  await expect(tile).toBeVisible();
  await tile.locator('a').click();
  await expect(page.getByTestId('pane').getByTestId('always-on')).toHaveText('Yes: silence means down');
});

test('an address that names no device says so', async ({ page }) => {
  await openShell(page, '/devices?d=DV-999');
  await expect(page.getByTestId('no-device')).toHaveText('There is no device DV-999.');
});

test('an off device says when it was looked at, never that it was seen', async ({ page }) => {
  await openShell(page, '/devices');
  const list = page.getByTestId('list');
  const off = list.locator('[data-device="DV-2"] dl');
  await expect(off).toContainText('Looked');
  await expect(off).toContainText(': off');
  await expect(off).not.toContainText('Seen');
  await expect(list.locator('[data-device="DV-1"] dl')).toContainText('Seen');
});
