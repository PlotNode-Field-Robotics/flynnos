import type { Page } from '@playwright/test';
import { expect, test } from './fixtures';
import { LINK, addVirtualAuthenticator, mockApi, newState } from './mockapi';

// Notes: a draft held over a session that ended comes back after sign-in
// (FT-1803). Chromium's virtual authenticator signs in again, so the page is
// never reloaded on the way. Synthetic data.
test.use({ baseURL: 'http://localhost:4173' });

const T = Date.UTC(2026, 11, 14, 12, 0, 0);
const NOTE = {
  id: 'NT-4', v: 'v:1', title: null, first_line: 'Synthetic fence plan', preview: 'Synthetic fence plan', body: 'Synthetic fence plan',
  tags: [], pinned: false, archived: false, for: null, label: null, source: null, author: 'flynn', mine: true,
  ticks: { done: 0, all: 0 }, photos: 0, about: [], created_ms: T, updated_ms: T, attachments: [], versions: 1, notes_about: [],
};

async function enrolled(page: Page, path: string) {
  await addVirtualAuthenticator(page);
  const state = await mockApi(page, newState({ notes: [NOTE] }));
  await page.goto(`/enrol#${LINK}`);
  await page.getByLabel('Name this device').fill('Synthetic test device');
  await page.getByRole('button', { name: 'Make the passkey' }).click();
  await expect(page.getByRole('heading', { name: 'Home' })).toBeVisible();
  await page.goto(path);
  const pane = page.getByRole('main').getByRole('region', { name: 'The open note' });
  return { state, pane, box: pane.getByRole('textbox', { name: 'Note', exact: true }), tags: pane.getByRole('textbox', { name: /^Tags/ }) };
}

/** The session ends on the server; coming back to the tab is what finds out. */
async function expireAndSignIn(page: Page, state: { signedIn: boolean }) {
  state.signedIn = false;
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  await expect(page).toHaveURL(/\/signin$/);
  expect(await page.evaluate(() => JSON.stringify(localStorage))).not.toContain('synthetic unsaved');
  await page.getByRole('button', { name: 'Sign in with a passkey' }).click();
}

const held = (page: Page) => page.evaluate(() => sessionStorage.getItem('flynnos.notes.draft'));

test('an edit not yet saved is back in the editor after signing in again', async ({ page }) => {
  const { state, pane, box, tags } = await enrolled(page, '/notes?id=NT-4');
  await pane.getByRole('button', { name: 'Edit', exact: true }).click();
  await box.fill('a synthetic unsaved change');
  await tags.fill('shed');
  await expireAndSignIn(page, state);
  await expect(page).toHaveURL(/\/notes\?id=NT-4$/);
  await expect(box).toHaveValue('a synthetic unsaved change');
  await expect(tags).toHaveValue('shed');
  await expect(pane.getByRole('button', { name: 'Save', exact: true })).toBeEnabled();
  expect(await held(page)).toBeNull();
});

test('a new note not yet saved is back after signing in again', async ({ page }) => {
  const { state, box } = await enrolled(page, '/notes');
  await page.getByRole('main').getByRole('button', { name: 'New note' }).click();
  await box.fill('a synthetic unsaved note');
  await expireAndSignIn(page, state);
  await expect(page).toHaveURL(/\/notes$/);
  await expect(box).toHaveValue('a synthetic unsaved note');
  expect(await held(page)).toBeNull();
});
