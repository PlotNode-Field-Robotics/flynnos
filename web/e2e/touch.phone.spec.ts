import { expect, openShell, test } from './fixtures';
import { findProblems, touchProblems, type Declared, type Probe } from './touch';

// FT-455: every action reachable by a keyboard shortcut also has a visible
// touch control on a phone. Actions declare their shortcut and their control
// in one place (src/lib/actions.svelte.ts); these tests enumerate that list.

const ROUTES = ['/', '/search', '/capture', '/assets', '/more', '/security', '/review', '/views', '/index'];

test('the rule itself: a shortcut-only action fails the check', () => {
  const nothing: Probe = { found: false, width: 0, height: 0, name: '', reachable: false };
  const ok: Probe = { found: true, width: 120, height: 44, name: 'Undo', reachable: true };
  const palette = { buttonVisible: true, lists: () => true };
  const act = (over: Partial<Declared>): Declared => ({
    id: 'note.undo',
    label: 'Undo',
    shortcut: 'mod+z',
    touch: 'button',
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

test('the Commands button opens the palette by touch and runs a command', async ({ page }) => {
  await openShell(page, '/');
  await page.getByRole('button', { name: 'Commands' }).tap();
  const palette = page.getByRole('dialog', { name: 'Commands' });
  await expect(palette).toBeVisible();
  await palette.getByRole('searchbox', { name: 'Find or capture' }).fill('search');
  await palette.getByRole('button', { name: /Go to Search/ }).tap();
  await expect(page).toHaveURL(/\/search$/);
  await expect(palette).toBeHidden();
});

test('Security is reachable by touch from More (its shortcut is only an extra)', async ({ page }) => {
  await openShell(page, '/more');
  await page.getByRole('button', { name: /Security/ }).tap();
  await expect(page).toHaveURL(/\/security$/);
});
