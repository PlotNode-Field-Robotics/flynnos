import type { Page } from '@playwright/test';
import { expect, openMenu, openShell, test } from './fixtures';

// FT-541 audit: Capture is a + at the top right that opens a dialog in the
// middle of the screen over a dimmed Portal, like the command palette. A text
// box, then the choices from the registry (lib/capture.svelte.ts): Note (a
// quick note, FT-864) and Ticket (an idea, still the default), both through
// the capture path and its offline queue. Capture left the More group; /capture still
// works and holds what waits. Runs at 1440 and 390 px; all text is synthetic.

const dialog = (page: Page) => page.locator('dialog[data-capture-dialog]');
const box = (page: Page) => dialog(page).getByRole('textbox', { name: 'Capture a thought' });

async function openCapture(page: Page) {
  await page.locator('header.topbar').getByRole('button', { name: 'Capture', exact: true }).click();
  await expect(dialog(page)).toBeVisible();
  return dialog(page);
}

test('the + at the top right opens a centred dialog over a dimmed Portal, with the box focused', async ({ page }) => {
  await openShell(page, '/');
  const plus = page.locator('header.topbar').getByRole('button', { name: 'Capture', exact: true });
  await expect(plus).toHaveText('');
  const p = await plus.boundingBox();
  expect(Math.round(p?.width ?? 0)).toBeGreaterThanOrEqual(44);
  // beside Search, at its left
  const s = await page.locator('header.topbar').getByRole('button', { name: 'Search', exact: true }).boundingBox();
  expect(Math.abs((p?.y ?? 0) - (s?.y ?? 0))).toBeLessThan(2);
  expect(p?.x ?? 0).toBeLessThan(s?.x ?? 0);

  const dlg = await openCapture(page);
  await expect(box(page)).toBeFocused();
  // modal: the page behind is dimmed by the backdrop and inert
  const css = await dlg.evaluate((el) => ({ modal: el.matches(':modal'), backdrop: getComputedStyle(el, '::backdrop').backgroundColor }));
  expect(css.modal).toBe(true);
  expect(css.backdrop).not.toBe('rgba(0, 0, 0, 0)');
  // centred on the screen
  const vw = page.viewportSize()!;
  const b = (await dlg.boundingBox())!;
  expect(Math.abs(b.x + b.width / 2 - vw.width / 2)).toBeLessThan(3);
  expect(Math.abs(b.y + b.height / 2 - vw.height / 2)).toBeLessThan(3);
  // Escape closes it
  await page.keyboard.press('Escape');
  await expect(dlg).toBeHidden();
});

test('the choices: Ticket is picked first, Note can be picked', async ({ page }) => {
  await openShell(page, '/');
  const dlg = await openCapture(page);
  const group = dlg.getByRole('radiogroup', { name: 'Save as' });
  const note = group.getByRole('radio', { name: /Note/ });
  const ticket = group.getByRole('radio', { name: /Ticket/ });
  await expect(note).toBeEnabled();
  await expect(note).toContainText('A note of your own');
  await expect(note).toHaveAttribute('aria-checked', 'false');
  await expect(ticket).toHaveAttribute('aria-checked', 'true');
  for (const r of [note, ticket]) expect((await r.boundingBox())?.height ?? 0).toBeGreaterThanOrEqual(44);
  await note.click();
  await expect(note).toHaveAttribute('aria-checked', 'true');
  await expect(ticket).toHaveAttribute('aria-checked', 'false');
});

test('Note saves a quick note through the capture path, longer than an idea may be', async ({ page }) => {
  const state = await openShell(page, '/');
  const dlg = await openCapture(page);
  await dlg.getByRole('radio', { name: /Note/ }).click();
  const text = 'synthetic shed list: hooks, two coats of paint, a new hinge for the door, and the long ladder';
  expect(text.length).toBeGreaterThan(80);
  await box(page).fill(text);
  await expect(dlg.getByText('Too long')).toHaveCount(0);
  await dlg.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(dlg.getByRole('status')).toContainText('Saved as NT-70, a note on Notes.');
  await expect(box(page)).toHaveValue('');
  expect(state.captureLog).toEqual([expect.objectContaining({ subject: text, as: 'note' })]);
});

test('offline, a note waits on this device and goes as a note when the server is back', async ({ page }) => {
  const state = await openShell(page, '/');
  await page.route('**/api/v1/capture', (r) => r.abort('internetdisconnected'));
  const dlg = await openCapture(page);
  await dlg.getByRole('radio', { name: /Note/ }).click();
  await box(page).fill('an offline synthetic note');
  await dlg.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(dlg.getByRole('status')).toContainText('Saved on this device. It is waiting to send');
  await page.unroute('**/api/v1/capture');
  await page.evaluate(() => window.dispatchEvent(new Event('online')));
  await expect.poll(() => state.captureLog.length).toBe(1);
  expect(state.captureLog[0]).toEqual(expect.objectContaining({ subject: 'an offline synthetic note', as: 'note' }));
});

test('a note queued offline is still a note after a reload; an idea beside it stays an idea', async ({ page }) => {
  const state = await openShell(page, '/');
  await page.route('**/api/v1/capture', (r) => r.abort('internetdisconnected'));
  const dlg = await openCapture(page);
  await box(page).fill('a reloaded synthetic idea');
  await dlg.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(dlg.getByRole('link', { name: '1 kept on this device' })).toBeVisible();
  await dlg.getByRole('radio', { name: /Note/ }).click();
  await box(page).fill('a reloaded synthetic note');
  await dlg.getByRole('button', { name: 'Save', exact: true }).click();
  // the count shows once the entry is read into the queue; the status once it is stored
  await expect(dlg.getByRole('link', { name: '2 kept on this device' })).toBeVisible();
  await expect(dlg.getByRole('status')).toContainText('Saved on this device. It is waiting to send');
  await page.reload();
  // read back from the device
  await openCapture(page);
  await expect(dialog(page).getByRole('link', { name: '2 kept on this device' })).toBeVisible();
  expect(state.captureLog).toHaveLength(0);
  await page.unroute('**/api/v1/capture');
  await page.evaluate(() => window.dispatchEvent(new Event('online')));
  await expect.poll(() => state.captureLog.length).toBe(2);
  expect(state.captureLog[0]).not.toHaveProperty('as');
  expect(state.captureLog[1]).toEqual(expect.objectContaining({ subject: 'a reloaded synthetic note', as: 'note' }));
});

test('Ticket files an idea through the capture path; the box empties for the next one', async ({ page }) => {
  const state = await openShell(page, '/notes');
  const dlg = await openCapture(page);
  await box(page).fill('a synthetic idea for the pump shed');
  await dlg.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(dlg.getByRole('status')).toContainText('Captured as FT-900, an idea ticket in the inbox.');
  await expect(box(page)).toHaveValue('');
  expect(state.captureLog.map((c) => c.subject)).toEqual(['a synthetic idea for the pump shed']);
  // the same body the Capture screen sends: subject and key, nothing else
  const body = JSON.parse(state.bodies.find((b) => b.includes('pump shed')) ?? '{}') as Record<string, unknown>;
  expect(Object.keys(body).sort()).toEqual(['idempotency_key', 'subject']);
  // Enter saves too
  await box(page).fill('a second synthetic idea');
  await box(page).press('Enter');
  await expect(dlg.getByRole('status')).toContainText('an idea ticket in the inbox');
  expect(state.captureLog).toHaveLength(2);
  // nothing moved under it
  await expect(page).toHaveURL(/\/notes$/);
  // the id is a link, and following it closes the box (FT-2010)
  await dlg.getByRole('link', { name: /^FT-\d+$/ }).click();
  await expect(page).toHaveURL(/\/i\/FT-\d+$/);
  await expect(dlg).toBeHidden();
});

test('offline, it waits on this device and goes when the server is back, as before', async ({ page }) => {
  const state = await openShell(page, '/');
  await page.route('**/api/v1/capture', (r) => r.abort('internetdisconnected'));
  const dlg = await openCapture(page);
  await box(page).fill('an offline synthetic idea');
  await dlg.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(dlg.getByRole('status')).toContainText('Saved on this device. It is waiting to send');
  expect(state.captureLog).toHaveLength(0);
  // the Capture page holds it, one tap away
  await dlg.getByRole('link', { name: '1 kept on this device' }).click();
  await expect(dlg).toBeHidden();
  await expect(page).toHaveURL(/\/capture$/);
  await expect(page.locator('[data-capture-waiting] li')).toHaveText(['an offline synthetic idea']);
  await page.unroute('**/api/v1/capture');
  await page.evaluate(() => window.dispatchEvent(new Event('online')));
  await expect(page.getByRole('heading', { name: /Waiting to send/ })).toHaveCount(0);
  expect(state.captureLog.map((c) => c.subject)).toEqual(['an offline synthetic idea']);
});

test('a refused capture is kept to change, and empty or too long text is not sent', async ({ page }) => {
  const state = await openShell(page, '/', { captureRefuse: ['refuse this synthetic idea'] });
  const dlg = await openCapture(page);
  await dlg.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(dlg.getByRole('alert')).toContainText('Type something to capture first.');
  await box(page).fill('x'.repeat(81));
  await expect(dlg).toContainText('Too long: 80 characters at most.');
  await dlg.getByRole('button', { name: 'Save', exact: true }).click();
  expect(state.captureLog).toHaveLength(0);
  await box(page).fill('refuse this synthetic idea');
  await dlg.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(dlg.getByRole('alert')).toContainText('kept on the Capture page');
});

test('Capture left the More group; /capture still works', async ({ page }) => {
  await openShell(page, '/');
  const nav = await openMenu(page);
  await expect(nav.getByRole('link', { name: 'Capture', exact: true })).toHaveCount(0);
  await page.goto('/capture');
  await expect(page.getByRole('main').getByRole('heading', { name: 'Capture', exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Capture it' })).toBeVisible();
});

test('an idea typed on several lines in the dialog goes as one (FT-1677)', async ({ page }) => {
  const state = await openShell(page, '/');
  const dlg = await openCapture(page);
  await box(page).fill('first line\nsecond line');
  await dlg.getByRole('button', { name: 'Save' }).click();
  await expect(dlg.getByRole('status')).toContainText('Captured as');
  expect(state.captureLog.map((c) => c.subject)).toEqual(['first line second line']);
});
