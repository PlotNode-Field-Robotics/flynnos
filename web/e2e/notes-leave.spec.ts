import type { Page } from '@playwright/test';
import { expect, openShell, test } from './fixtures';

// Notes: typed text that no save has kept survives Back, the top bar's Search,
// a save that answers late, and a re-read of the note (FT-1709). Synthetic data.

const T = Date.UTC(2026, 11, 14, 12, 0, 0);

const note = (id: string, body: string) => ({
  id,
  v: 'v:1',
  title: null,
  first_line: body,
  preview: body,
  body,
  tags: [] as string[],
  pinned: false,
  archived: false,
  for: null,
  label: null,
  source: null,
  author: 'flynn',
  mine: true,
  ticks: { done: 0, all: 0 },
  photos: 0,
  about: [],
  created_ms: T,
  updated_ms: T,
  attachments: [],
  versions: 1,
  notes_about: [],
});

const parts = (page: Page) => {
  const pane = page.getByRole('main').getByRole('region', { name: 'The open note' });
  return { pane, box: pane.getByRole('textbox', { name: 'Note', exact: true }) };
};

test('a declined Back or Search keeps the draft, and history stays whole', async ({ page }) => {
  await openShell(page, '/notes', { notes: [note('NT-4', 'Synthetic fence plan')] });
  const { pane, box } = parts(page);
  await page.getByRole('main').getByRole('link', { name: /Synthetic fence plan/ }).click();
  await pane.getByRole('button', { name: 'Edit', exact: true }).click();
  await box.fill('a synthetic unsaved change');
  let asked = 0;
  let leave = false;
  page.on('dialog', (d) => {
    asked += 1;
    void (leave ? d.accept() : d.dismiss());
  });
  await page.evaluate(() => history.back());
  await expect.poll(() => asked).toBe(1);
  await expect(page).toHaveURL(/\/notes\?id=NT-4$/);
  await expect(box).toHaveValue('a synthetic unsaved change');
  const search = page.locator('header').getByRole('button', { name: 'Search', exact: true });
  await search.click();
  await expect.poll(() => asked).toBe(2);
  await expect(page).toHaveURL(/\/notes\?id=NT-4$/);
  await expect(box).toHaveValue('a synthetic unsaved change');
  // said yes: Back goes where it would have, and Forward still finds the note
  leave = true;
  await page.evaluate(() => history.back());
  await expect(page).toHaveURL(/\/notes$/);
  await page.evaluate(() => history.forward());
  await expect(page).toHaveURL(/\/notes\?id=NT-4$/);
  expect(asked).toBe(3);
});

/**
 * Hold the answer to the next apply until the returned function is called. A
 * create is planned first (applyOnce): the plan is answered at once.
 */
async function heldCommand(page: Page, answer: Record<string, unknown>, apply: () => void) {
  let release = () => {};
  const gate = new Promise<void>((r) => (release = r));
  await page.route('**/api/v1/command', async (r) => {
    const { mode } = JSON.parse(r.request().postData() ?? '{}') as { mode?: string };
    if (mode === 'plan') return r.fulfill({ json: { plan_id: 'pl-1', preview: [] } });
    await gate;
    apply();
    await r.fulfill({ json: answer });
  });
  return () => release();
}

test('text typed while a save is on its way is kept', async ({ page }) => {
  const n = note('NT-4', 'Synthetic fence plan');
  await openShell(page, '/notes?id=NT-4', { notes: [n] });
  const release = await heldCommand(page, { ok: true }, () => Object.assign(n, { v: 'v:2', body: 'first words' }));
  const { pane, box } = parts(page);
  await pane.getByRole('button', { name: 'Edit', exact: true }).click();
  await box.fill('first words');
  const save = pane.getByRole('button', { name: 'Save', exact: true });
  await save.click();
  await box.fill('first words, and more');
  release();
  await expect(pane).toContainText('What you typed since is not saved yet.');
  await expect(box).toHaveValue('first words, and more');
  await expect(save).toBeEnabled();
});

test('text typed while a new note is being made goes on as its draft', async ({ page }) => {
  const made = note('NT-9', 'first words');
  const state = await openShell(page, '/notes', { notes: [] });
  const release = await heldCommand(page, { ok: true, applied: 1, created: ['NT-9'] }, () => state.notes.push(made));
  const { pane, box } = parts(page);
  await page.getByRole('main').getByRole('button', { name: 'New note' }).click();
  await box.fill('first words');
  await pane.getByRole('button', { name: 'Save', exact: true }).click();
  await box.fill('first words, and more');
  release();
  await expect(page).toHaveURL(/\/notes\?id=NT-9$/);
  await expect(pane).toContainText('What you typed since is not saved yet.');
  await expect(box).toHaveValue('first words, and more');
});

test('coming back to the tab reads the note again, never over the draft', async ({ page }) => {
  const n = note('NT-4', 'Synthetic fence plan');
  await openShell(page, '/notes?id=NT-4', { notes: [n] });
  const { pane, box } = parts(page);
  await pane.getByRole('button', { name: 'Edit', exact: true }).click();
  await box.fill('my synthetic words');
  Object.assign(n, { v: 'v:2', body: 'written elsewhere' });
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  await expect(pane).toContainText('written elsewhere');
  await expect(box).toHaveValue('my synthetic words');
});

for (const [status, words] of [
  [404, 'no longer exists on the server'],
  [500, 'could not be read again'],
] as const) {
  test(`a re-read answered ${status} leaves the draft in the editor`, async ({ page }) => {
    await openShell(page, '/notes?id=NT-4', { notes: [note('NT-4', 'Synthetic fence plan')] });
    const { pane, box } = parts(page);
    await pane.getByRole('button', { name: 'Edit', exact: true }).click();
    await box.fill('my synthetic words');
    await page.route('**/api/v1/notes/NT-4', (r) => r.fulfill({ status, json: { error: 'synthetic' } }));
    await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
    await expect(pane).toContainText(words);
    await expect(box).toHaveValue('my synthetic words');
    await expect(pane.getByRole('button', { name: 'Save', exact: true })).toBeEnabled();
    await expect(pane.getByRole('button', { name: 'Cancel', exact: true })).toBeEnabled();
  });
}
