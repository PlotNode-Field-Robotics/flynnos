import type { Page } from '@playwright/test';
import { expect, openShell, test } from './fixtures';

// FT-1521: a failed re-read keeps the open ticket on screen. FT-1524: an answer
// that is lost or is a server error is never called "not saved", and the retry
// goes under the same idempotency key. The API is the mock in mockapi.ts
// (synthetic data).

const itemArea = (page: Page) => ((page.viewportSize()?.width ?? 0) >= 1100 ? page.locator('[data-ticket-pane]') : page.getByRole('main'));
const changed = (seq: number) => `event: changed\ndata: {"kind":"item","id":"FT-1","seq":${seq}}\n\n`;
const bad = { status: 502, contentType: 'text/html', body: 'bad gateway' };

test('a failed refresh keeps the ticket and the typed comment, and says so', async ({ page }) => {
  const state = await openShell(page, '/i/FT-1', { eventsRetryMs: 100 });
  const area = itemArea(page);
  const box = area.getByRole('textbox', { name: 'Add a comment' });
  await box.fill('half a synthetic thought');
  state.itemFail = true;
  state.events.push(changed(990));
  await expect(page.getByTestId('refresh-failed')).toContainText('Could not refresh');
  await expect(page.getByRole('heading', { level: 1, name: 'Change the synthetic generator oil' })).toBeVisible();
  await expect(box).toHaveValue('half a synthetic thought');
  // the next good read takes the line away
  state.itemFail = false;
  state.events.push(changed(991));
  await expect(page.getByTestId('refresh-failed')).toHaveCount(0);
  await expect(box).toHaveValue('half a synthetic thought');
});

for (const [what, as] of [
  ['a dropped connection', null],
  ['a 502', 502],
] as const) {
  test(`${what} after a field save: not called "not saved", and Save sends the same apply`, async ({ page }) => {
    const state = await openShell(page, '/i/FT-1', { loseAnswerAs: as });
    const area = itemArea(page);
    state.loseAnswer.add('update');
    await area.getByRole('button', { name: 'Edit Status' }).click();
    await area.getByRole('combobox', { name: 'Status' }).selectOption('doing');
    const note = page.getByTestId('save-note');
    await expect(note).toContainText('it is not known whether this was saved');
    await expect(note).not.toContainText('Nothing was saved');
    await area.getByRole('button', { name: 'Save', exact: true }).click();
    await expect(note).toHaveText('Saved.');
    const applies = state.commands.filter((c) => c.mode === 'apply');
    expect(applies).toHaveLength(2);
    expect(applies[1]).toEqual(applies[0]);
    expect(state.commands.filter((c) => c.mode === 'plan')).toHaveLength(1);
    expect(state.receipts.size).toBe(1);
  });
}

test('a note whose answer was a 502 is saved again under the same key, from one plan', async ({ page }) => {
  await openShell(page, '/i/FT-1');
  const sent: Record<string, unknown>[] = [];
  await page.route('**/api/v1/command', async (r) => {
    const env = r.request().postDataJSON() as Record<string, unknown>;
    sent.push(env);
    if (env.mode === 'apply' && sent.filter((e) => e.mode === 'apply').length === 1) return r.fulfill(bad);
    const body = env.mode === 'plan' ? { plan_id: 'pl-41', preview: [] } : { ok: true, replayed: true, created: ['NT-9'] };
    return r.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify(body) });
  });
  const section = itemArea(page).getByTestId('notes-about');
  await section.getByRole('button', { name: '+ Note about this' }).click();
  await section.getByRole('textbox', { name: 'Note about FT-1' }).fill('a synthetic note');
  await section.getByRole('button', { name: 'Save note' }).click();
  await expect(section).toContainText('it is not known whether this was saved');
  await section.getByRole('button', { name: 'Save note' }).click();
  await expect(section.getByRole('textbox', { name: 'Note about FT-1' })).toHaveCount(0);
  expect(sent.map((e) => e.mode)).toEqual(['plan', 'apply', 'apply']);
  expect(sent[2]).toEqual(sent[1]);
});

test('Find capture: a 502 after the write keeps the key, so trying again files once', async ({ page }) => {
  const state = await openShell(page, '/');
  const keys: string[] = [];
  await page.route('**/api/v1/capture', async (r) => {
    const { idempotency_key: key } = r.request().postDataJSON() as { idempotency_key: string };
    keys.push(key);
    if (keys.length > 1) return r.fallback();
    state.captured.set(key, 'FT-900');
    return r.fulfill(bad);
  });
  await page.keyboard.press('ControlOrMeta+k');
  const dlg = page.getByRole('dialog', { name: 'Commands' });
  await dlg.getByRole('searchbox', { name: 'Find or capture' }).fill('a synthetic thought');
  await dlg.getByRole('button', { name: 'Capture it' }).click();
  await expect(dlg.getByRole('alert')).toContainText('Trying again is safe');
  await dlg.getByRole('button', { name: 'Try again' }).click();
  await expect(dlg.getByRole('status').filter({ hasText: 'aptured' })).toBeVisible();
  expect(keys).toHaveLength(2);
  expect(keys[1]).toBe(keys[0]);
  expect(state.captured.size).toBe(1);
});

test('Hand to Claude: a 502 after the write keeps the key, so trying again hands over once', async ({ page }) => {
  const state = await openShell(page, '/i/FT-1');
  let lost = false;
  await page.route('**/api/v1/handoff', async (r) => {
    if (lost) return r.fallback();
    lost = true;
    const b = r.request().postDataJSON() as { about: string; note: string; idempotency_key: string };
    state.handoffs.push({ key: b.idempotency_key, about: b.about, note: b.note });
    return r.fulfill(bad);
  });
  await page.getByRole('button', { name: 'More actions' }).click();
  await page.getByTestId('handoff-menu').click();
  await page.getByLabel('Note for Claude about FT-1').fill('ring the synthetic electrician');
  await page.getByRole('button', { name: 'Send' }).click();
  await expect(page.getByTestId('handoff').getByRole('alert')).toContainText('safe');
  await page.getByRole('button', { name: 'Try again' }).click();
  await expect(page.getByTestId('handoff-done')).toContainText('Already handed over');
  expect(state.handoffs).toHaveLength(1);
});

test('a change after a save that got no answer does not say nothing of yours was saved', async ({ page }) => {
  const state = await openShell(page, '/i/FT-1');
  const area = itemArea(page);
  state.loseAnswer.add('update');
  await area.getByRole('heading', { level: 1 }).click();
  await area.getByRole('textbox', { name: 'Title' }).fill('A first synthetic title');
  await area.getByRole('button', { name: 'Save', exact: true }).click();
  const note = page.getByTestId('save-note');
  await expect(note).toContainText('it is not known whether this was saved');
  await area.getByRole('textbox', { name: 'Title' }).fill('A second synthetic title');
  await area.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(note).toContainText('perhaps by your own earlier save');
  await expect(note).not.toContainText('nothing of yours was saved');
});

test('a note edit with no answer promises nothing about a retry', async ({ page }) => {
  const T = Date.UTC(2026, 11, 14, 12, 0, 0);
  const body = 'Synthetic list\n- [ ] measure the wall';
  const sparse = { v: 'v:1', title: null, first_line: 'Synthetic list', preview: 'Synthetic list', tags: [], pinned: false, archived: false, for: null, label: null, source: null, author: 'flynn', mine: true, ticks: { done: 0, all: 1 }, photos: 0, about: [], created_ms: T, updated_ms: T, attachments: [], versions: 1, notes_about: [] };
  await openShell(page, '/notes?id=NT-3', { notes: [{ ...sparse, id: 'NT-3', body }] as never });
  await page.route('**/api/v1/command', (r) => r.fulfill(bad));
  await page.getByRole('main').getByRole('checkbox', { name: 'measure the wall' }).click();
  await expect(page.getByRole('main')).toContainText('Look at what is shown before you try again');
  await expect(page.getByRole('main')).not.toContainText('not written twice');
});
