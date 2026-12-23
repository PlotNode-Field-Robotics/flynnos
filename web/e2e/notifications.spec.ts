import type { Page } from '@playwright/test';
import { DRAWER_BELOW, expect, openMenu, test } from './fixtures';
import { APPROVAL_ID, approvalRecord, mockApi, newState, type MockState } from './mockapi';

// FT-541 audit 2: the bell goes to the Notifications page on a phone (like any
// other place, with Back) and opens a centred box on a big screen.
//
// FT-541 audit: Notifications replace "need a look". The coloured dot and the
// "N need a look" line are gone from the side menu, and so is the count beside
// Home. The bell at the bottom left opens a list with one row per waiting
// thing (waiting approvals, items waiting on Flynn, ARCADE, devices down), each
// opening its item; the count is a bubble beside "Notifications", on the rail
// and in the drawer too. Only real rows (RL-16). Runs at 1440 and 390 px; all
// data is synthetic (the stock mock has one question waiting and one device down).

type Obj = Record<string, any>; // eslint-disable-line @typescript-eslint/no-explicit-any

const phone = (page: Page) => (page.viewportSize()?.width ?? 0) < DRAWER_BELOW;
const panel = (page: Page) => page.getByRole('region', { name: 'Notifications' });

function quiet(state: MockState) {
  (state.home.health as Obj).devices = { worst: null, checked: 0, off: 0, targets: [] };
  state.home.digest = { ...state.home.digest, needs_flynn: { total: 0, rows: [] } };
}

async function start(page: Page, state: MockState, path = '/') {
  await mockApi(page, state);
  await page.goto(path);
  await expect(page.getByRole('main')).toBeVisible();
}

/** The bell's count, read from the menu (the drawer on a phone, closed again); null: no bubble. */
async function expectCount(page: Page, n: string | null) {
  const bubble = (await openMenu(page)).getByTestId('bell-count');
  if (n === null) await expect(bubble).toHaveCount(0);
  else await expect(bubble).toContainText(n);
  if (phone(page)) await page.keyboard.press('Escape');
}

async function openBell(page: Page) {
  const nav = await openMenu(page);
  await nav.getByRole('button', { name: /Notifications/ }).click();
  await expect(panel(page)).toBeVisible();
  return { panel: panel(page) };
}

test('a phone goes to the Notifications page, with Back; a big screen opens a centred box', async ({ page }) => {
  await start(page, newState({ signedIn: true }), '/notes');
  await openBell(page);
  if (phone(page)) {
    await expect(page).toHaveURL(/\/notifications$/);
    await expect(page.getByRole('dialog', { name: 'Menu' })).toBeHidden();
    await expect(page.getByTestId('top-title')).toHaveText('Notifications');
    await page.locator('header.topbar').getByRole('button', { name: 'Back', exact: true }).click();
    await expect(page).toHaveURL(/\/notes$/);
  } else {
    const box = page.getByRole('dialog', { name: 'Notifications' });
    await expect(box).toBeVisible();
    await expect(page).toHaveURL(/\/notes$/);
    const b = await box.boundingBox();
    const w = page.viewportSize()!.width;
    // in the middle of the screen, not beside the menu
    expect(Math.abs((b?.x ?? 0) + (b?.width ?? 0) / 2 - w / 2)).toBeLessThan(4);
    await page.keyboard.press('Escape');
    await expect(box).toBeHidden();
  }
});

test('no dot, no "need a look" line and no count beside Home; the bubble sits beside Notifications', async ({ page }) => {
  await start(page, newState({ signedIn: true }));
  const nav = await openMenu(page);
  await expect(nav).toContainText('Notifications');
  await expect(nav.getByText(/need a look/)).toHaveCount(0);
  await expect(nav.getByText('All quiet')).toHaveCount(0);
  await expect(nav.getByTestId('light-status')).toHaveCount(0);
  await expect(nav.getByTestId('light-badge')).toHaveCount(0);
  await expect(nav.locator('[data-menu="home"] .badge')).toHaveCount(0);
  // the real count: one question waiting, one device down
  const bubble = nav.getByTestId('bell-count');
  await expect(bubble).toContainText('2');
  // right beside the word, in the same row
  const word = await nav.getByRole('button', { name: /Notifications/ }).getByText('Notifications', { exact: true }).boundingBox();
  const b = await bubble.boundingBox();
  expect(Math.abs((b?.y ?? 0) + (b?.height ?? 0) / 2 - ((word?.y ?? 0) + (word?.height ?? 0) / 2))).toBeLessThan(8);
  expect((b?.x ?? 0) - ((word?.x ?? 0) + (word?.width ?? 0))).toBeLessThan(24);
  // the light's edge still says the state
  await expect(nav).toHaveAttribute('data-light', 'needs');
});

test('the bell lists each waiting thing as its own row, and a row opens its item', async ({ page }) => {
  await start(page, newState({ signedIn: true }), '/notes');
  const { panel: list } = await openBell(page);
  const rows = list.locator('[data-notice]');
  await expect(rows).toHaveCount(2);
  await expect(rows.nth(0)).toContainText('FT-900 Synthetic question for the owner');
  await expect(rows.nth(0)).toHaveAttribute('href', '/i/FT-900');
  await expect(rows.nth(1)).toContainText('Synthetic router: Down');
  await expect(rows.nth(1)).toContainText('does not answer');
  for (const r of await rows.all()) expect((await r.boundingBox())?.height ?? 0).toBeGreaterThanOrEqual(44);
  await rows.nth(0).click();
  await expect(page).toHaveURL(/\/i\/FT-900$/);
  // the panel (and on a phone the drawer) closes on a pick
  await expect(panel(page)).toBeHidden();
  if (phone(page)) await expect(page.getByRole('dialog', { name: 'Menu' })).toBeHidden();
  // a machine row opens Home, where its reading is
  await (await openBell(page)).panel.locator('[data-notice="device:dev-a"]').click();
  await expect(page).toHaveURL(/\/$/);
});

test('a waiting approval is a row that opens its own page; the count adds it', async ({ page }) => {
  const state = newState({ signedIn: true, approvals: { ...newState().approvals, record: approvalRecord() } });
  await start(page, state);
  await expectCount(page, '3');
  const { panel: list } = await openBell(page);
  const row = list.locator(`[data-notice="approval:${APPROVAL_ID}"]`);
  await expect(row).toContainText('Set Inverter A charge current from 40 A to 30 A');
  await expect(row).toContainText('Face ID');
  // a full page load on purpose: the approval page gets its own page rules
  await expect(row).toHaveAttribute('href', `/approve/${APPROVAL_ID}`);
  // approvals come first
  await expect(list.locator('[data-notice]').first()).toHaveAttribute('data-notice', `approval:${APPROVAL_ID}`);
});

test('more waiting than the digest lists: the count is the real total, one row says how many more', async ({ page }) => {
  const state = newState({ signedIn: true });
  const d = state.home.digest as Obj;
  d.needs_flynn = { total: 5, rows: [d.needs_flynn.rows[0]] };
  await start(page, state);
  await expectCount(page, '6');
  const { panel: list } = await openBell(page);
  const more = list.locator('[data-notice="item:more"]');
  await expect(more).toContainText('4 more waiting on you');
  await more.click();
  await expect(page).toHaveURL(/\/work$/);
});

test('nothing waiting: no bubble, and the list says so', async ({ page }) => {
  const state = newState({ signedIn: true });
  quiet(state);
  await start(page, state);
  await expectCount(page, null);
  const { panel: list } = await openBell(page);
  await expect(list).toContainText('Nothing waiting');
  await expect(list.locator('[data-notice]')).toHaveCount(0);
});

test('with no answers yet there is no count and no row, never a made-up one', async ({ page }) => {
  const state = newState({ signedIn: true });
  state.home.fail = true;
  await start(page, state);
  await expectCount(page, null);
  const { panel: list } = await openBell(page);
  await expect(list.locator('[data-notice]')).toHaveCount(0);
});

test('a down device with its question waiting is one notice and is counted once', async ({ page }) => {
  const state = newState({ signedIn: true });
  quiet(state);
  const targets = [{ id: 'DV-1', name: 'bench', state: 'down', word: 'Down', important: true }];
  (state.home.health as Obj).devices = { worst: 'down', checked: 1, off: 0, targets };
  const rows = [{ id: 'FT-7', kind: 'question', title: 'bench is Down (up:DV-1)' }];
  state.home.digest = { ...state.home.digest, needs_flynn: { total: 1, rows } };
  await start(page, state);
  await expect(page.getByTestId('the-line')).toContainText('1 device is down: bench.');
  await expect(page).toHaveTitle('(1) FlynnOS');
  await expectCount(page, '1');
  const { panel: box } = await openBell(page);
  await expect(box).toContainText('bench is Down (up:DV-1)');
  await expect(box).not.toContainText('bench: Down');
});
