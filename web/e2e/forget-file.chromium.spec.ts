import { expect, test } from './fixtures';
import { LINK, PNG_HASH, ZIP_HASH, addVirtualAuthenticator, mockApi, newState, type StoredFileMock } from './mockapi';

// 'Forget this file' (FT-1554): the sheet says what the file is and where it is
// used; forgetting takes a tick and a passkey check (the owner step-up).

// a passkey needs a host name; the default address is an IP
test.use({ baseURL: 'http://localhost:4173' });

const T0 = Date.UTC(2026, 11, 1, 12, 0, 0);
const DONE = 'Forgotten. The same file cannot be uploaded again.';

function stored(name: string, over: Partial<StoredFileMock> = {}): StoredFileMock {
  return {
    size: 2048, mime: 'application/zip', names: [name], uploaded: { at: T0, by: 'desk-a' }, uses: ['FT-1 attachment LK-11'],
    places: [{ item: 'FT-1', kind: 'task', live: true, link: 'LK-11' }],
    hidden: 0, blockers: [], text_stays_in_history: false, ...over,
  };
}

async function start(page: import('@playwright/test').Page, over: Parameters<typeof newState>[0] = {}) {
  const state = newState({ storedFiles: { [ZIP_HASH]: stored('parts list.zip'), [PNG_HASH]: stored('wiring diagram.png') }, ...over });
  await mockApi(page, state);
  await addVirtualAuthenticator(page);
  await page.goto(`/enrol#${LINK}`);
  await page.getByLabel('Name this device').fill('Synthetic test phone');
  await page.getByRole('button', { name: 'Make the passkey' }).click();
  await expect(page.getByRole('heading', { name: 'Home' })).toBeVisible();
  return state;
}

/** Open the sheet for the archive on FT-1, through its menu. */
async function openSheet(page: import('@playwright/test').Page) {
  await page.goto('/i/FT-1');
  await page.getByRole('tab', { name: /Files/ }).click();
  const row = page.locator('[data-attachment="LK-11"]');
  await expect(row.getByTestId('forget-open')).toBeHidden();
  await row.getByLabel('More for parts list.zip').click();
  await row.getByTestId('forget-open').click();
  return { row, sheet: page.getByTestId('forget-sheet') };
}

const tick = (page: import('@playwright/test').Page) => page.getByLabel('I understand this cannot be undone').check();

test('forget a file: what it is, a tick, the passkey, then the row says so', async ({ page }) => {
  const state = await start(page);
  const { row, sheet } = await openSheet(page);
  await expect(sheet).toContainText('parts list.zip');
  await expect(sheet).toContainText('application/zip, 2.0 KB');
  await expect(sheet).toContainText(/Uploaded .*2026.* by desk-a/);
  await expect(sheet.getByRole('link', { name: 'FT-1' })).toHaveAttribute('href', '/i/FT-1');
  await expect(sheet).toContainText('ARCADE keeps the last 14');
  await expect(sheet).not.toContainText('text pulled out');
  const go = page.getByTestId('forget-passkey');
  await expect(go).toBeDisabled();
  await tick(page);
  await go.click();
  await expect(page.getByTestId('forget-note')).toHaveText(DONE);
  await expect(go).toHaveCount(0);
  await expect(row.getByTestId('attachment-forgotten')).toContainText('Forgotten by Flynn on');
  await expect(row.getByLabel('More for parts list.zip')).toHaveCount(0);
  expect(state.ownerApplied).toEqual([{ op: 'forget_file', blob: `blob:sha256:${ZIP_HASH}`, uses: ['FT-1 attachment LK-11'] }]);
});

test('a blocked file says what blocks it and has no button', async ({ page }) => {
  await start(page, {
    storedFiles: { [ZIP_HASH]: stored('parts list.zip', { blockers: ['PRC-2 (live procedure Synthetic drill) needs this file'], text_stays_in_history: true }) },
  });
  const { sheet } = await openSheet(page);
  await expect(page.getByTestId('forget-blocked')).toContainText('PRC-2');
  await expect(sheet).toContainText('and so does text pulled out of it');
  await expect(page.getByTestId('forget-passkey')).toHaveCount(0);
});

test('a note about the name and a use in a comment are shown; the comment does not block', async ({ page }) => {
  const note = 'No name is recorded for this file. It is synthetic.';
  await start(page, {
    storedFiles: {
      [ZIP_HASH]: stored('unused', {
        names: [], name_note: note, uses: ['FT-1 comment cm-3'],
        places: [{ item: 'FT-1', kind: 'task', live: true, comment: 'cm-3' }],
      }),
    },
  });
  const { sheet } = await openSheet(page);
  await expect(page.getByTestId('forget-name-note')).toHaveText(note);
  await expect(sheet).not.toContainText('This file has no name');
  await expect(page.getByTestId('forget-places')).toContainText('mentioned in a comment');
  await expect(sheet.getByRole('link', { name: 'FT-1' })).toBeVisible();
  await tick(page);
  await expect(page.getByTestId('forget-passkey')).toBeEnabled();
});

test('uses that changed meanwhile delete nothing and are shown again', async ({ page }) => {
  const state = await start(page);
  const { sheet } = await openSheet(page);
  await tick(page);
  const f = state.storedFiles[ZIP_HASH]!;
  f.uses = [...f.uses, 'hidden 1'];
  f.hidden = 1;
  await page.getByTestId('forget-passkey').click();
  await expect(page.getByTestId('forget-note')).toContainText('changed meanwhile');
  await expect(sheet).toContainText('1 hidden use');
  await expect(page.getByTestId('forget-passkey')).toBeDisabled();
  expect(state.ownerApplied).toEqual([]);
});

test('closing the sheet forgets nothing, and the tick does not carry over', async ({ page }) => {
  const state = await start(page);
  const { row } = await openSheet(page);
  await tick(page);
  await page.getByRole('dialog').getByRole('button', { name: 'Close' }).click();
  await expect(page.getByTestId('forget-sheet')).toHaveCount(0);
  await row.getByLabel('More for parts list.zip').click();
  await row.getByTestId('forget-open').click();
  await expect(page.getByTestId('forget-passkey')).toBeDisabled();
  expect(state.ownerApplied).toEqual([]);
});

test('Enter never forgets; Space on the focused button does', async ({ page }) => {
  const state = await start(page);
  await openSheet(page);
  const go = page.getByTestId('forget-passkey');
  await expect(go).not.toBeFocused();
  await page.keyboard.press('Tab');
  await expect(go).not.toBeFocused();
  await tick(page);
  await go.focus();
  await page.keyboard.press('Enter');
  await expect(go).toHaveText('Forget it with Face ID / Touch ID');
  expect(state.calls).not.toContain('POST /owner/begin');
  await page.keyboard.press('Space');
  await expect(page.getByTestId('forget-note')).toHaveText(DONE);
});

test('a delete not finished is said', async ({ page }) => {
  await start(page, { purgeIncomplete: true });
  await openSheet(page);
  await tick(page);
  await page.getByTestId('forget-passkey').click();
  await expect(page.getByTestId('forget-note')).toContainText('has not finished deleting it');
});

test('a lost answer is not called done or refused', async ({ page }) => {
  await start(page, { loseAnswer: new Set(['forget_file']) });
  await openSheet(page);
  await tick(page);
  await page.getByTestId('forget-passkey').click();
  await expect(page.getByTestId('forget-note')).toContainText('not known whether the file was forgotten');
});

test('an older version of an article file can be forgotten from its menu', async ({ page }) => {
  const old = 'd'.repeat(64);
  const file = { blob: `blob:sha256:${'e'.repeat(64)}`, size: 512, mime: 'application/zip', at: T0, by: 'desk-a', caption: null };
  const state = await start(page, {
    detail: {
      'CDX-1': {
        id: 'CDX-1', kind: 'article', v: 'v:3', title: 'Synthetic standing note', created: T0, updated: T0, closed: null,
        provenance: { by: 'desk-a', prov: 'agent' }, fields: [], parent: null, children: [], links: [], history: [],
        article: {
          type: 'note', area: null, why: null, body: 'Synthetic text.', notes: null, tags: [], need: [], applies: {}, claims: [],
          pinned: false, favorite: false, label: null, current: 3, versions: [], review: { state: 'unchecked', v: 3 },
          files: [{ ...file, name: 'synthetic.zip', versions: 2, older: [{ ...file, blob: `blob:sha256:${old}` }] }],
        },
      },
    },
    storedFiles: { [old]: stored('synthetic.zip', { uses: [], places: [] }) },
  });
  await page.goto('/i/CDX-1');
  await page.getByText('Older versions').click();
  await page.getByLabel(/^More for synthetic\.zip, 512 bytes/).click();
  await page.getByTestId('forget-open').filter({ visible: true }).click();
  await expect(page.getByTestId('forget-sheet')).toContainText('It is not used anywhere');
  await tick(page);
  await page.getByTestId('forget-passkey').click();
  await expect(page.getByTestId('forget-note')).toHaveText(DONE);
  await expect(page.locator('ul.older').first()).toContainText('Forgotten by Flynn on');
  expect(state.ownerApplied).toHaveLength(1);
});

test('a long name and 40 uses fit the screen', async ({ page }) => {
  const name = `${'synthetic-very-long-name-'.repeat(8)}.zip`;
  const places = Array.from({ length: 40 }, (_, i) => ({ item: `FT-${i + 1}`, kind: 'task', live: i % 2 === 0, link: `LK-${i + 1}` }));
  await start(page, { storedFiles: { [ZIP_HASH]: stored(name, { places, uses: places.map((p) => p.link) }) } });
  const { sheet } = await openSheet(page);
  await expect(sheet.getByRole('link')).toHaveCount(40);
  await expect(sheet).toContainText('(removed)');
  expect(await sheet.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
  await page.getByTestId('forget-passkey').scrollIntoViewIfNeeded();
  await expect(page.getByTestId('forget-passkey')).toBeInViewport();
});
