import { expect, openMenu, openShell, test } from './fixtures';
import { APPROVAL_ID, approvalRecord, mockApi, newState } from './mockapi';
import type { Locator, Page } from '@playwright/test';

// FT-541 part (b): the menu's edit mode (the lock), reorder by keyboard and
// by drag, the eye that hides an entry, Reset; the order is kept on this
// device across a reload. Then Settings, Profile and the bell at the bottom.

const DEFAULT = ['Home', 'Tickets', 'Codex', 'GEM', 'Notes'];

/** The names of the main places, in the order the menu shows them. */
async function mainNames(nav: Locator): Promise<string[]> {
  const links = nav.getByRole('list').first().getByRole('link');
  // Home carries the light's count after its name; keep the name only
  return (await links.allInnerTexts()).map((t) => t.split('\n')[0]!.trim());
}

async function editRows(nav: Locator): Promise<string[]> {
  const rows = nav.getByRole('list', { name: 'Main places, editing' }).locator('[data-menu-row]');
  return rows.evaluateAll((els) => els.map((e) => e.getAttribute('data-menu-row') ?? ''));
}

async function startEditing(page: Page): Promise<Locator> {
  const nav = await openMenu(page);
  await nav.getByRole('button', { name: 'Edit menu' }).click();
  await expect(nav.getByRole('list', { name: 'Main places, editing' })).toBeVisible();
  return nav;
}

test('the lock opens edit mode; arrow keys move, the eye hides, and the order is kept on reload', async ({ page }) => {
  await openShell(page);
  expect(await mainNames(await openMenu(page))).toEqual(DEFAULT);
  if ((page.viewportSize()?.width ?? 0) < 870) await page.keyboard.press('Escape');

  let nav = await startEditing(page);
  // Tickets down two places, from the keyboard
  const grip = nav.getByRole('button', { name: 'Move Tickets' });
  await grip.focus();
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('ArrowDown');
  await expect.poll(() => editRows(nav)).toEqual(['home', 'codex', 'gem', 'tickets', 'notes']);
  await expect(nav.getByRole('button', { name: 'Move Tickets' })).toBeFocused();
  await expect(nav.locator('[aria-live="polite"]')).toHaveText('Tickets moved to 4 of 5.');
  // hide Codex: still listed (dimmed) while editing, gone after
  await nav.getByRole('button', { name: 'Hide Codex' }).click();
  await expect(nav.getByRole('button', { name: 'Show Codex' })).toHaveAttribute('aria-pressed', 'false');
  await nav.getByRole('button', { name: 'Done', exact: true }).click();
  expect(await mainNames(nav)).toEqual(['Home', 'GEM', 'Tickets', 'Notes']);

  // kept on this device
  await page.reload();
  await expect(page.getByRole('main')).toBeVisible();
  nav = await openMenu(page);
  expect(await mainNames(nav)).toEqual(['Home', 'GEM', 'Tickets', 'Notes']);
  // and still navigates
  await nav.getByRole('link', { name: 'Tickets', exact: true }).click();
  await expect(page).toHaveURL(/\/views\?kind=task/);

  // Reset puts the first order back
  nav = await startEditing(page);
  await nav.getByRole('button', { name: 'Reset' }).click();
  await expect.poll(() => editRows(nav)).toEqual(['home', 'tickets', 'codex', 'gem', 'notes']);
  await nav.getByRole('button', { name: 'Done', exact: true }).click();
  expect(await mainNames(nav)).toEqual(DEFAULT);
  expect(await page.evaluate(() => localStorage.getItem('flynnos.menu'))).toBeNull();
});

test('a handle can be dragged with the pointer', async ({ page }) => {
  await openShell(page);
  const nav = await startEditing(page);
  const grip = nav.getByRole('button', { name: 'Move Notes' });
  const top = await nav.locator('[data-menu-row="home"]').boundingBox();
  const g = await grip.boundingBox();
  expect(top && g).toBeTruthy();
  await page.mouse.move(g!.x + g!.width / 2, g!.y + g!.height / 2);
  await page.mouse.down();
  await page.mouse.move(g!.x + g!.width / 2, top!.y + 4, { steps: 12 });
  await page.mouse.up();
  await expect.poll(() => editRows(nav)).toEqual(['notes', 'home', 'tickets', 'codex', 'gem']);
  await nav.getByRole('button', { name: 'Done', exact: true }).click();
  await page.reload();
  expect(await mainNames(await openMenu(page))).toEqual(['Notes', 'Home', 'Tickets', 'Codex', 'GEM']);
});

test('Settings and Profile are reached from the bottom of the menu', async ({ page }) => {
  await openShell(page);
  await (await openMenu(page)).getByRole('link', { name: 'Settings', exact: true }).click();
  await expect(page).toHaveURL(/\/settings$/);
  await expect(page.getByRole('main').getByRole('heading', { name: 'Settings', exact: true })).toBeVisible();
  // the signed-in person, last in the menu, opens Profile
  await (await openMenu(page)).getByTestId('menu-user').click();
  await expect(page).toHaveURL(/\/profile$/);
  await expect(page.getByRole('main').getByRole('heading', { name: 'Profile', exact: true })).toBeVisible();
  await expect((await openMenu(page)).getByTestId('menu-user')).toHaveAttribute('aria-current', 'page');
  if ((page.viewportSize()?.width ?? 0) < 870) await page.keyboard.press('Escape');
  // the theme set here is the one Appearance keeps
  await page.locator('[data-profile-theme="amber-bbs"]').click();
  expect(await page.evaluate(() => document.documentElement.getAttribute('data-theme'))).toBe('amber-bbs');
  await page.getByRole('main').getByRole('link', { name: 'Open Security' }).click();
  await expect(page).toHaveURL(/\/security$/);
});

// (the bell's rows are covered in full by notifications.spec.ts; the stock
// mock has a question waiting and a device down, so "nothing" needs a quiet one)
test('the bell says nothing is waiting when nothing is', async ({ page }) => {
  const state = newState({ signedIn: true });
  (state.home.health as Record<string, unknown>).devices = { worst: null, checked: 0, off: 0, targets: [] };
  state.home.digest = { ...state.home.digest, needs_flynn: { total: 0, rows: [] } };
  await mockApi(page, state);
  await page.goto('/');
  const nav = await openMenu(page);
  await nav.getByRole('button', { name: 'Notifications' }).click();
  await expect(page.getByRole('region', { name: 'Notifications' })).toContainText('Nothing waiting');
  await expect(nav.getByTestId('bell-count')).toHaveCount(0);
});

test('the bell counts a waiting approval and links to it', async ({ page }) => {
  const state = newState({ signedIn: true, approvals: { ...newState().approvals, record: approvalRecord() } });
  (state.home.health as Record<string, unknown>).devices = { worst: null, checked: 0, off: 0, targets: [] };
  state.home.digest = { ...state.home.digest, needs_flynn: { total: 0, rows: [] } };
  await mockApi(page, state);
  await page.goto('/');
  const nav = await openMenu(page);
  await expect(nav.getByTestId('bell-count')).toContainText('1');
  await nav.getByRole('button', { name: /Notifications/ }).click();
  const link = page.getByRole('region', { name: 'Notifications' }).getByRole('link', { name: /Set Inverter A charge current/ });
  await expect(link).toHaveAttribute('href', `/approve/${APPROVAL_ID}`);
});
