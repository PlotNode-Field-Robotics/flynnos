import { expect, openMenu, openShell, test } from './fixtures';
import { declaredActions, findProblems, menuKey, probeSelector, touchProblems, type Declared, type Probe } from './touch';

// FT-455: every action reachable by a keyboard shortcut also has a visible
// touch control on a phone. Actions declare their shortcut and their control
// in one place (src/lib/actions.svelte.ts); these tests enumerate that list.

const ROUTES = ['/', '/search', '/capture', '/assets', '/more', '/security', '/review', '/views', '/categories', '/profile', '/settings'];

test('the rule itself: a shortcut-only action fails the check', () => {
  const nothing: Probe = { found: false, width: 0, height: 0, name: '', reachable: false };
  const ok: Probe = { found: true, width: 120, height: 44, name: 'Undo', reachable: true };
  const palette = { buttonVisible: true, lists: () => true };
  const act = (over: Partial<Declared>): Declared => ({
    id: 'note.undo',
    label: 'Undo',
    shortcut: 'mod+z',
    touch: 'button',
    via: null,
    enabled: true,
    ...over,
  });

  // a control on screen, big enough, named, uncovered: fine
  expect(findProblems([act({})], () => ok, palette)).toEqual([]);
  // a shortcut with no touch control declared at all
  expect(findProblems([act({ touch: null })], () => ok, palette)).toEqual([
    expect.stringContaining('no touch control declared'),
  ]);
  // declared, but nothing visible on screen
  expect(findProblems([act({})], () => nothing, palette)).toEqual([expect.stringContaining('no visible')]);
  // too small, unnamed, covered
  expect(findProblems([act({})], () => ({ ...ok, height: 30 }), palette)).toEqual([expect.stringContaining('smaller than')]);
  expect(findProblems([act({})], () => ({ ...ok, name: '' }), palette)).toEqual([expect.stringContaining('accessible name')]);
  expect(findProblems([act({})], () => ({ ...ok, reachable: false }), palette)).toEqual([expect.stringContaining('covered')]);
  // palette: the Commands button must be visible and must list it
  expect(findProblems([act({ touch: 'palette' })], () => nothing, { buttonVisible: false, lists: () => true })).toEqual([
    expect.stringContaining('Commands button is not visible'),
  ]);
  expect(findProblems([act({ touch: 'palette' })], () => nothing, { buttonVisible: true, lists: () => false })).toEqual([
    expect.stringContaining('does not list it'),
  ]);
  // an action that is switched off needs no control
  expect(findProblems([act({ touch: null, enabled: false })], () => nothing, palette)).toEqual([]);
  // menu: its own entry, or the entry of the screen that holds it (via)
  expect(findProblems([act({ touch: 'menu' })], () => ok, palette)).toEqual([]);
  expect(findProblems([act({ touch: 'menu' })], () => nothing, palette)).toEqual([expect.stringContaining('menu entry')]);
  const asked: string[] = [];
  findProblems([act({ touch: 'menu', via: 'more' })], (id) => (asked.push(id), ok), palette);
  expect(asked).toEqual([menuKey('more')]);
  // extra (the palette while its button is hidden): fine only if nothing lives only in the palette
  const extra = act({ id: 'palette.open', touch: 'extra', shortcut: 'mod+k' });
  expect(findProblems([extra, act({ touch: 'menu' })], () => ok, { buttonVisible: false, lists: () => true })).toEqual([]);
  expect(findProblems([extra, act({ touch: 'palette' })], () => ok, { buttonVisible: false, lists: () => true })).toEqual([
    expect.stringContaining('can only be reached through it'),
    expect.stringContaining('Commands button is not visible'),
  ]);
});

test('on a phone every declared action has a visible, big, named, uncovered control', async ({ page }) => {
  await openShell(page, '/');
  for (const path of ROUTES) {
    await page.goto(path);
    await expect(page.getByRole('main')).toBeVisible();
    // the screen's own actions register when it mounts
    if (path === '/security') await expect(page.getByRole('heading', { name: 'Security' })).toBeVisible();
    expect(await touchProblems(page), `touch controls on ${path}`).toEqual([]);
  }
});

// FT-541 audit: the Commands button is hidden (the palette stays, as Cmd K);
// what it listed is reached by touch from the top bar and the menu instead
test('the Commands button is hidden; Search in the top bar opens Search by touch', async ({ page }) => {
  await openShell(page, '/');
  await expect(page.getByRole('button', { name: 'Commands' })).toHaveCount(0);
  await page.locator('header.topbar').getByRole('button', { name: 'Search', exact: true }).tap();
  await expect(page).toHaveURL(/\/search$/);
});

test('a menu action one tap further has its button on that screen', async ({ page }) => {
  await openShell(page, '/');
  const via = (await declaredActions(page)).filter((a) => a.enabled && a.touch === 'menu' && a.via);
  expect(via.length).toBeGreaterThan(0);
  for (const a of via) {
    const nav = await openMenu(page);
    await nav.locator(`[data-menu="${a.via}"]`).tap();
    await expect(page.getByRole('main')).toBeVisible();
    const p = await probeSelector(page, `[data-action="${a.id}"]`);
    expect(p.found, `${a.id} on the ${a.via} screen`).toBe(true);
    expect(Math.min(p.width, p.height), `${a.id} target size`).toBeGreaterThanOrEqual(44);
    expect(p.name, `${a.id} name`).not.toBe('');
  }
});

test('Security is reachable by touch from All screens (its shortcut is only an extra)', async ({ page }) => {
  await openShell(page, '/more');
  await page.getByRole('button', { name: /Security/ }).tap();
  await expect(page).toHaveURL(/\/security$/);
});
