import { expect, test } from './fixtures';
import { LINK, PNG_HASH, ZIP_HASH, addVirtualAuthenticator, mockApi, newState, type StoredFileMock } from './mockapi';

// Files not attached to anything (FT-1554): the Codex chip opens the list;
// each file can be downloaded to look at, or forgotten from its menu.

// a passkey needs a host name; the default address is an IP
test.use({ baseURL: 'http://localhost:4173' });

const T0 = Date.UTC(2026, 11, 1, 12, 0, 0);

const row = (hex: string, names: string[], name_hidden = false) => ({
  blob: `blob:sha256:${hex}`, names, name_hidden, never_used: true, from: null as { item: string; removed_at: number | null } | null, mime: 'application/zip', size: 2048, uploaded: { at: T0, by: 'desk-a' },
});

const stored: StoredFileMock = {
  size: 2048, mime: 'application/zip', names: ['parts list.zip'], uploaded: { at: T0, by: 'desk-a' }, uses: [],
  places: [], hidden: 0, blockers: [], text_stays_in_history: false,
};

async function start(page: import('@playwright/test').Page, over: Parameters<typeof newState>[0] = {}) {
  const state = newState(over);
  await mockApi(page, state);
  await addVirtualAuthenticator(page);
  await page.goto(`/enrol#${LINK}`);
  await page.getByLabel('Name this device').fill('Synthetic test phone');
  await page.getByRole('button', { name: 'Make the passkey' }).click();
  await expect(page.getByRole('heading', { name: 'Home' })).toBeVisible();
  await page.goto('/codex');
  return state;
}

const chip = (page: import('@playwright/test').Page) => page.getByRole('button', { name: /files? waits? for a page/ });
const taken = (hex: string, names: string[], item: string, removed_at: number | null) => ({
  ...row(hex, names), never_used: false, from: { item, removed_at },
});

test('the chip opens the list, and a file is forgotten from its menu', async ({ page }) => {
  const state = await start(page, {
    storedFiles: { [ZIP_HASH]: stored },
    loose: { files: [row(ZIP_HASH, ['parts list.zip']), row(PNG_HASH, []), row('c'.repeat(64), [], true)], total: 3, never: 3, hidden: 2 },
  });
  await expect(page.getByTestId('loose-files')).toHaveCount(0);
  await chip(page).click();
  const list = page.getByTestId('loose-files');
  await expect(list).toContainText('They stay until you forget them.');
  await expect(list.getByRole('heading', { name: 'Never attached to anything (3)' })).toBeVisible();
  await expect(list.getByTestId('loose-removed')).toHaveCount(0);
  await expect(list).toContainText('2 more files are used only by records that are not shown here.');
  const first = list.locator(`[data-loose="${ZIP_HASH}"]`);
  await expect(first).toContainText('parts list.zip');
  await expect(first).toContainText('application/zip, 2.0 KB');
  await expect(first).toContainText(/Uploaded .*2026.* by desk-a/);
  await expect(first.getByRole('link', { name: 'Download to look at it' })).toHaveAttribute('href', `/api/v1/owner/files/${ZIP_HASH}`);
  await expect(list.locator(`[data-loose="${PNG_HASH}"]`)).toContainText('No name');
  const unnamed = list.locator(`[data-loose="${'c'.repeat(64)}"]`);
  await expect(unnamed).toContainText('Name not shown');
  await expect(unnamed.getByRole('link')).toHaveCount(0);
  expect(await list.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);

  await first.getByLabel('More for parts list.zip').click();
  await first.getByTestId('forget-open').click();
  await page.getByLabel('I understand this cannot be undone').check();
  await page.getByTestId('forget-passkey').click();
  await expect(page.getByTestId('forget-note')).toContainText('Forgotten.');
  await expect(first).toHaveCount(0);
  await expect(chip(page)).toContainText('2 files wait');
  expect(state.ownerApplied).toEqual([{ op: 'forget_file', blob: `blob:sha256:${ZIP_HASH}`, uses: [] }]);
});

test('a list that cannot be read says so, and can be asked again', async ({ page }) => {
  const state = await start(page, { loose: { files: [row(ZIP_HASH, ['parts list.zip'])], total: 1, never: 1, hidden: 0 } });
  await expect(chip(page)).toBeVisible();
  state.loose = null;
  await chip(page).click();
  const list = page.getByTestId('loose-files');
  await expect(list.getByRole('alert')).toContainText('could not be loaded');
  state.loose = { files: [], total: 0, never: 0, hidden: 0 };
  await list.getByRole('button', { name: 'Try again' }).click();
  await expect(page.getByTestId('loose-empty')).toHaveText('There are no such files now.');
});

test('after the last file is forgotten the list can still be closed', async ({ page }) => {
  await start(page, {
    storedFiles: { [ZIP_HASH]: stored },
    loose: { files: [{ ...row(ZIP_HASH, ['parts list.zip']), older: ['CDX-1'] }], total: 1, never: 1, hidden: 0 },
  });
  await chip(page).click();
  const list = page.getByTestId('loose-files');
  await expect(list).toContainText('An older version of CDX-1 uses this.');
  await list.getByLabel('More for parts list.zip').click();
  await list.getByTestId('forget-open').click();
  await page.getByLabel('I understand this cannot be undone').check();
  await page.getByTestId('forget-passkey').click();
  await expect(page.getByTestId('forget-note')).toContainText('Forgotten.');
  await page.getByRole('dialog').getByRole('button', { name: 'Close' }).click();
  await expect(page.getByTestId('loose-empty')).toBeVisible();
  await chip(page).click();
  await expect(list).toHaveCount(0);
});

test('files from removed things are their own group, each saying from what', async ({ page }) => {
  await start(page, {
    loose: { files: [row(ZIP_HASH, ['parts list.zip']), taken(PNG_HASH, ['old photo.png'], 'CDX-40', T0), taken('c'.repeat(64), ['note.txt'], 'FT-12', null)], total: 3, never: 1, hidden: 0 },
  });
  await expect(chip(page)).toContainText('1 file waits for a page');
  await chip(page).click();
  const list = page.getByTestId('loose-files');
  await expect(list.getByRole('heading', { level: 3 })).toHaveText(['Never attached to anything (1)', 'From something that was removed (2)']);
  await expect(list.getByTestId('loose-never').locator('li')).toHaveCount(1);
  const removed = list.getByTestId('loose-removed');
  await expect(removed.locator(`[data-loose="${PNG_HASH}"]`)).toContainText(/was on CDX-40, removed .*2026/);
  await expect(removed.locator(`[data-loose="${'c'.repeat(64)}"]`)).toContainText('taken off FT-12');
  expect(await list.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
});

test('with only files from removed things the chip says so and opens them', async ({ page }) => {
  await start(page, { loose: { files: [taken(PNG_HASH, ['old photo.png'], 'CDX-40', T0)], total: 1, never: 0, hidden: 0 } });
  await expect(chip(page)).toHaveCount(0);
  await page.getByRole('button', { name: '1 file from removed things' }).click();
  await expect(page.getByTestId('loose-removed')).toContainText('old photo.png');
  await expect(page.getByTestId('loose-never')).toHaveCount(0);
});

test('a group the cap left no room for says its files are not shown', async ({ page }) => {
  await start(page, { loose: { files: [row(ZIP_HASH, ['parts list.zip'])], total: 2, never: 1, hidden: 0 } });
  await chip(page).click();
  await expect(page.getByTestId('loose-removed')).toContainText('These are not shown');
});

const three = () => ({
  files: [row(ZIP_HASH, ['parts list.zip']), taken(PNG_HASH, ['old photo.png'], 'CDX-40', T0), taken('c'.repeat(64), ['note.txt'], 'FT-12', null)],
  total: 3,
  never: 1,
  hidden: 0,
});

test('files are ticked and unticked, and closing the sheet changes nothing', async ({ page }) => {
  const state = await start(page, { loose: three() });
  await chip(page).click();
  const list = page.getByTestId('loose-files');
  await expect(list.getByRole('checkbox')).toHaveCount(0);
  await list.getByRole('button', { name: 'Choose files' }).click();
  await expect(list.getByRole('checkbox')).toHaveCount(3);
  await expect(list.getByRole('checkbox', { checked: true })).toHaveCount(0);
  const open = list.getByTestId('loose-bar').getByRole('button');
  await expect(open).toHaveText('Forget 0 files…');
  await expect(open).toBeDisabled();
  await list.getByRole('checkbox', { name: 'parts list.zip' }).check();
  await expect(open).toHaveText('Forget 1 file…');
  await list.getByRole('checkbox', { name: 'parts list.zip' }).uncheck();
  await expect(open).toBeDisabled();
  await list.getByRole('button', { name: 'Tick all in this group (2)' }).click();
  await expect(open).toHaveText('Forget 2 files…');
  await list.getByRole('button', { name: 'Untick all in this group (2)' }).click();
  await expect(open).toBeDisabled();
  await list.getByRole('button', { name: 'Tick all in this group (2)' }).click();
  await open.click();
  const sheet = page.getByTestId('forget-set-sheet');
  await expect(sheet.getByTestId('forget-set-names').locator('li')).toHaveText([/old photo\.png/, /note\.txt/]);
  await expect(sheet.getByTestId('forget-set-warning')).toContainText('This cannot be undone.');
  await expect(page.getByTestId('forget-set-passkey')).toBeDisabled();
  expect(await sheet.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
  await page.getByRole('dialog').getByRole('button', { name: 'Close' }).click();
  await expect(sheet).toHaveCount(0);
  await expect(open).toHaveText('Forget 2 files…');
  expect(state.ownerPlans.size).toBe(0);
  expect(state.ownerApplied).toEqual([]);
});

test('one passkey check forgets the ticked files and names the one that stayed', async ({ page }) => {
  const state = await start(page, { loose: three(), comesIntoUse: ['c'.repeat(64)] });
  await chip(page).click();
  const list = page.getByTestId('loose-files');
  await list.getByRole('button', { name: 'Choose files' }).click();
  await list.getByRole('checkbox', { name: 'parts list.zip' }).check();
  await list.getByRole('button', { name: 'Tick all in this group (2)' }).click();
  await list.getByTestId('loose-bar').getByRole('button', { name: 'Forget 3 files…' }).click();
  await page.getByLabel('I understand this cannot be undone').check();
  await page.getByTestId('forget-set-passkey').click();
  await expect(page.getByTestId('forget-set-note')).toContainText('2 files forgotten.');
  await expect(page.getByTestId('forget-set-left')).toContainText('note.txt');
  await expect(page.getByTestId('forget-set-left')).toContainText('something may use it now');
  await expect(list.locator('li')).toHaveCount(1);
  await expect(chip(page)).toHaveCount(0);
  await expect(page.getByRole('button', { name: '1 file from removed things' })).toBeVisible();
  await expect(list.getByRole('checkbox')).toHaveCount(0);
  expect(state.ownerApplied).toEqual([{ op: 'forget_files', blobs: [ZIP_HASH, PNG_HASH, 'c'.repeat(64)].map((h) => `blob:sha256:${h}`) }]);
});

test('a group over the cap ticks its first 100 and then unticks', async ({ page }) => {
  const files = Array.from({ length: 150 }, (_, n) => row(n.toString(16).padStart(64, '0'), [`file ${n}.zip`]));
  await start(page, { loose: { files, total: 150, never: 150, hidden: 0 } });
  await chip(page).click();
  const list = page.getByTestId('loose-files');
  await list.getByRole('button', { name: 'Choose files' }).click();
  await list.getByRole('button', { name: 'Tick the first 100 of 150' }).click();
  await expect(list.getByRole('checkbox', { checked: true })).toHaveCount(100);
  await expect(list.getByRole('checkbox', { name: 'file 100.zip' })).toBeDisabled();
  await expect(list.getByTestId('loose-bar')).toContainText('100 is the most at once.');
  await expect(list.getByTestId('loose-bar').getByRole('button')).toHaveText('Forget 100 files…');
  await list.getByRole('button', { name: 'Untick all' }).click();
  await expect(list.getByRole('checkbox', { checked: true })).toHaveCount(0);
});

test('a left file is said before the passkey check, and the ticks stay on their files', async ({ page }) => {
  const state = await start(page, { loose: three(), blockedAtPlan: ['c'.repeat(64)] });
  await chip(page).click();
  const list = page.getByTestId('loose-files');
  await list.getByRole('button', { name: 'Choose files' }).click();
  await list.getByRole('checkbox', { name: 'old photo.png' }).check();
  await list.getByRole('checkbox', { name: 'note.txt' }).check();
  // under him: one file goes, a new one arrives
  const added = row('d'.repeat(64), ['new scan.zip']);
  state.loose = { files: [added, ...three().files.slice(1)], total: 3, never: 1, hidden: 0 };
  await list.getByTestId('loose-bar').getByRole('button', { name: 'Forget 2 files…' }).click();
  const sheet = page.getByTestId('forget-set-sheet');
  await expect(sheet.getByTestId('forget-set-names')).toContainText(/Uploaded .*2026.* by desk-a/);
  await expect(sheet.getByTestId('forget-set-names')).toContainText(/was on CDX-40, removed .*2026/);
  await expect(sheet.getByTestId('forget-set-names')).toContainText('taken off FT-12');
  await page.getByLabel('I understand this cannot be undone').check();
  await page.getByTestId('forget-set-passkey').click();
  await expect(sheet.getByTestId('forget-set-note')).toContainText('1 of the ticked files cannot go. Nothing is forgotten yet.');
  await expect(sheet.getByTestId('forget-set-left')).toContainText('note.txt');
  await expect(sheet.getByTestId('forget-set-names').locator('li')).toHaveText([/old photo\.png/]);
  await expect(page.getByTestId('forget-set-passkey')).toBeDisabled();
  expect(state.ownerApplied).toEqual([]);
  await expect(list).toContainText('new scan.zip');
  await expect(list).not.toContainText('parts list.zip');
  await expect(list.getByRole('checkbox', { name: 'new scan.zip' })).not.toBeChecked();
  await expect(list.getByRole('checkbox', { name: 'old photo.png' })).toBeChecked();
  await expect(list.getByRole('checkbox', { name: 'note.txt' })).toBeChecked();
});
