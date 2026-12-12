import AxeBuilder from '@axe-core/playwright';
import type { Page } from '@playwright/test';
import { expect, openShell, test } from './fixtures';
import { newState, type MockItem } from './mockapi';

// FT-690: a ticket's Links tab adds and removes links and sets the parent
// epic, each through the command route (plan, then apply). The mock answers in
// the server's shapes; the real rules are tested in Rust (crates/flynnosd).

const T = 1_760_000_000_000;
const item = (id: string, kind: string, title: string, over: Partial<MockItem> = {}): MockItem => ({ id, kind, title, status: 'todo', tags: [], updated: T, v: 'v:4', seq: 50, ...over });

/** FT-27 on its Links tab, with a few more items on this device. */
async function openLinks(page: Page) {
  const base = newState();
  const state = await openShell(page, '/i/FT-27', {
    items: [
      ...base.items,
      item('FT-27', 'task', 'Synthetic shed light: wire the switch'),
      item('FT-28', 'bug', 'Synthetic breaker trips', { status: 'confirmed' }),
      item('FT-9', 'epic', 'Synthetic upkeep', { status: 'active' }),
      item('FT-69', 'epic', 'A synthetic garden', { status: 'active' }),
      item('FT-688', 'epic', 'Synthetic workshop', { status: 'active' }),
      item('AS-1', 'asset', 'Synthetic generator'),
    ],
  });
  const area = (page.viewportSize()?.width ?? 0) >= 1100 ? page.locator('[data-ticket-pane]') : page.getByRole('main');
  await area.getByRole('tab', { name: /^Links/ }).click();
  return { state, area, panel: area.getByRole('tabpanel') };
}

const ops = (state: { commands: Record<string, unknown>[] }) => state.commands.filter((c) => c.mode === 'plan').flatMap((c) => c.ops as Record<string, unknown>[]);

test('links read as words in the right direction', async ({ page }) => {
  const { panel } = await openLinks(page);
  await expect(panel.locator('.rel')).toHaveText(['Part of', 'Contains', 'Blocks', 'Relates to', 'References']);
});

test('a link is found by words, given a relation and saved; "blocked by" is written from the other end', async ({ page }) => {
  const { state, area, panel } = await openLinks(page);
  await panel.getByTestId('add-link').click();
  const form = panel.getByTestId('link-form');
  const find = form.getByRole('searchbox', { name: 'Ticket or article' });
  await expect(find).toBeFocused();
  // tickets and articles only, and never the ticket itself
  await find.fill('synthetic');
  await expect(form.getByRole('button', { name: /FT-28/ })).toContainText('Relates to');
  await expect(form.getByRole('button', { name: /CDX-1/ })).toBeVisible();
  await expect(form.getByRole('button', { name: /AS-1|FT-27/ })).toHaveCount(0);
  await find.fill('ft-1');
  await form.getByRole('button', { name: /FT-1 / }).click();
  const how = form.getByRole('combobox', { name: 'How they relate' });
  await expect(how.locator('option')).toHaveText(['Blocks', 'Blocked by', 'Fixes', 'Fixed by', 'Relates to', 'Duplicates', 'Duplicated by']);
  await how.selectOption({ label: 'Blocked by' });
  await expect(form.getByTestId('link-says')).toHaveText('FT-27 blocked by FT-1');
  await form.getByRole('button', { name: 'Save link' }).click();
  await expect(page.getByTestId('save-note')).toHaveText('Link added.');
  await expect(form).toHaveCount(0);
  await expect(panel.locator('[data-rel="link"]').last()).toContainText('Blocked by');
  await expect(panel.locator('[data-rel="link"]').last()).toContainText('FT-1');
  await expect(area.getByRole('tab', { name: 'Links 6' })).toBeVisible();
  expect(ops(state)).toEqual([{ op: 'link', from: 'FT-1', type: 'blocks', to: 'FT-27' }]);
  expect(state.commands.map((c) => c.mode)).toEqual(['plan', 'apply']);
});

test('an article offers only the relations that fit it', async ({ page }) => {
  const { state, panel } = await openLinks(page);
  await panel.getByTestId('add-link').click();
  const form = panel.getByTestId('link-form');
  await form.getByRole('searchbox').fill('cdx-1');
  await page.keyboard.press('Enter');
  const how = form.getByRole('combobox', { name: 'How they relate' });
  await expect(how.locator('option')).toHaveText(['Relates to', 'References', 'Referenced by']);
  await how.selectOption({ label: 'References' });
  await form.getByRole('button', { name: 'Save link' }).click();
  await expect(page.getByTestId('save-note')).toHaveText('Link added.');
  expect(ops(state)).toEqual([{ op: 'link', from: 'FT-27', type: 'references', to: 'CDX-1' }]);
});

test("a loop and a link that is already there say so in the server's words, and write nothing", async ({ page }) => {
  const { state, panel } = await openLinks(page);
  const add = async (relation: string) => {
    await panel.getByTestId('add-link').click();
    const form = panel.getByTestId('link-form');
    await form.getByRole('searchbox').fill('ft-2');
    await form.getByRole('button', { name: /FT-2 / }).click();
    await form.getByRole('combobox').selectOption({ label: relation });
    await form.getByRole('button', { name: 'Save link' }).click();
  };
  const note = page.getByTestId('save-note');
  await add('Blocked by');
  await expect(note).toHaveText('The server refused it: a blocks link from FT-2 to FT-27 would make a cycle. Nothing was saved.');
  // the form stays, so another relation can be picked
  await panel.getByRole('button', { name: 'Cancel' }).click();
  await add('Blocks');
  await expect(note).toHaveText('FT-27 already has this blocks link. Nothing was changed.');
  expect(state.commands.every((c) => c.mode === 'plan')).toBe(true);
  await expect(panel.locator('[data-rel="link"]')).toHaveCount(3);
});

test('a closed ticket offers no new link or parent, says why, and its links can still be removed', async ({ page }) => {
  const { state, panel, area } = await openLinks(page);
  await area.getByTestId('close-toggle').click();
  await expect(page.getByTestId('save-note')).toHaveText('Closed.');
  await expect(panel.getByTestId('links-closed')).toHaveText('This ticket is closed. Reopen it to add a link or change its parent epic.');
  await expect(panel.getByTestId('add-link')).toHaveCount(0);
  await expect(panel.getByTestId('set-parent')).toHaveCount(0);
  page.once('dialog', (d) => void d.accept());
  await panel.getByRole('button', { name: 'Remove link: Blocks FT-2', exact: true }).click();
  await expect(page.getByTestId('save-note')).toHaveText('Link removed.');
  expect(ops(state).at(-1)).toEqual({ op: 'unlink', link: 'LK-3' });
  await area.getByTestId('close-toggle').click();
  await expect(panel.getByTestId('add-link')).toBeVisible();
});

test('a closed ticket at the other end is refused in the server\'s words', async ({ page }) => {
  const { state, panel } = await openLinks(page);
  (state.detail['FT-1'] as { closed: unknown }).closed = { t: T, by: 'flynn' };
  await panel.getByTestId('add-link').click();
  const form = panel.getByTestId('link-form');
  await form.getByRole('searchbox').fill('ft-1');
  await form.getByRole('button', { name: /FT-1 / }).click();
  await form.getByRole('combobox').selectOption({ label: 'Blocked by' });
  await form.getByRole('button', { name: 'Save link' }).click();
  await expect(page.getByTestId('save-note')).toHaveText('The server refused it: FT-1 is closed and cannot be changed. Nothing was saved.');
});

const UNKNOWN = 'No clear answer came back, so it is not known whether this was saved.';

test('a lost answer to an added link is never called "not saved"; the list shows what the server has', async ({ page }) => {
  const { state, panel } = await openLinks(page);
  state.loseAnswer.add('link');
  await panel.getByTestId('add-link').click();
  const form = panel.getByTestId('link-form');
  await form.getByRole('searchbox').fill('ft-1');
  await form.getByRole('button', { name: /FT-1 / }).click();
  await form.getByRole('button', { name: 'Save link' }).click();
  const note = page.getByTestId('save-note');
  await expect(note).toHaveText(`${UNKNOWN} The list below shows what the server has now: look at it before you try again.`);
  await expect(note).not.toContainText('Nothing was saved');
  await expect(panel.locator('[data-rel="link"]')).toHaveCount(4);
  // a second try finds it there and writes nothing
  await form.getByRole('button', { name: 'Save link' }).click();
  await expect(note).toHaveText('FT-27 already has this relates link. Nothing was changed.');
});

test('a lost answer to a removed link says so, and does not claim a list it could not read', async ({ page }) => {
  const { state, panel } = await openLinks(page);
  state.loseAnswer.add('unlink');
  page.on('dialog', (d) => void d.accept());
  const note = page.getByTestId('save-note');
  await panel.getByRole('button', { name: 'Remove link: Blocks FT-2', exact: true }).click();
  await expect(note).toHaveText(`${UNKNOWN} The list below shows what the server has now: look at it before you try again.`);
  await expect(panel.locator('[data-rel="link"]')).toHaveCount(2);
  // a gateway error after the apply, and the ticket cannot be read again
  await page.route('**/api/v1/command', async (route) => {
    if ((route.request().postDataJSON() as { mode: string }).mode !== 'apply') return route.fallback();
    state.itemFail = true;
    return route.fulfill({ status: 502, contentType: 'text/html', body: 'bad gateway' });
  });
  await panel.getByRole('button', { name: 'Remove link: Relates to FT-28', exact: true }).click();
  await expect(note).toHaveText(`${UNKNOWN} Reload the page and look at the list before you try again.`);
});

test('a half-typed description survives a link and a new parent, and an edit made while the picker is open is no conflict', async ({ page }) => {
  const { state, area, panel } = await openLinks(page);
  const note = page.getByTestId('save-note');
  // the picker is open; the priority is changed meanwhile, which gives the ticket a new version
  await panel.getByTestId('set-parent').click();
  await area.getByTestId('fields').locator('[data-field="priority"]').first().click();
  await area.getByRole('combobox', { name: 'Priority' }).selectOption('low');
  await expect(note).toHaveText('Saved.');
  const desc = area.getByTestId('description');
  await desc.getByRole('button', { name: /^Edit/ }).click();
  await desc.getByRole('textbox').fill('Half typed');
  const form = panel.getByTestId('parent-form');
  await form.getByRole('combobox', { name: 'Parent epic' }).selectOption('FT-69');
  await form.getByRole('button', { name: 'Save parent' }).click();
  await expect(note).toHaveText('Parent epic saved.');
  page.once('dialog', (d) => void d.accept());
  await panel.getByRole('button', { name: 'Remove link: Blocks FT-2', exact: true }).click();
  await expect(note).toHaveText('Link removed.');
  await expect(desc.getByRole('textbox')).toHaveValue('Half typed');
  await desc.getByRole('button', { name: 'Save' }).click();
  await expect(note).toHaveText('Saved.');
  expect(ops(state).map((o) => o.op)).toEqual(['update', 'move', 'unlink', 'update']);
});

test('removing a link asks first; the parent, the children and server-made links have no remove button', async ({ page }) => {
  const { state, panel } = await openLinks(page);
  await expect(panel.locator('[data-rel="parent"], [data-rel="child"]').getByRole('button')).toHaveCount(0);
  const remove = panel.getByRole('button', { name: 'Remove link: Blocks FT-2', exact: true });
  page.once('dialog', (d) => void d.dismiss());
  await remove.click();
  expect(state.commands).toHaveLength(0);
  let asked = '';
  page.once('dialog', (d) => {
    asked = d.message();
    void d.accept();
  });
  await remove.click();
  await expect(page.getByTestId('save-note')).toHaveText('Link removed.');
  expect(asked).toContain('Blocks FT-2');
  await expect(panel.locator('[data-rel="link"]')).toHaveCount(2);
  expect(ops(state)).toEqual([{ op: 'unlink', link: 'LK-3' }]);
  // a link the server wrote
  (state.detail['FT-27'] as { links: { removable: boolean }[] }).links[0]!.removable = false;
  await page.reload();
  await panel.page().getByRole('tab', { name: /^Links/ }).click();
  await expect(panel.getByRole('button', { name: /^Remove link/ })).toHaveCount(1);
});

test('the parent epic is picked from a list by number, highest first, and can be cleared', async ({ page }) => {
  const { state, panel } = await openLinks(page);
  await panel.getByTestId('set-parent').click();
  const form = panel.getByTestId('parent-form');
  const epic = form.getByRole('combobox', { name: 'Parent epic' });
  await expect(epic).toHaveValue('FT-9');
  await expect(epic.locator('option')).toHaveText(['No epic', 'FT-688 · Synthetic workshop', 'FT-69 · A synthetic garden', 'FT-9 · Synthetic upkeep']);
  await form.getByRole('searchbox', { name: 'Find an epic' }).fill('garden');
  await expect(epic.locator('option')).toHaveText(['No epic', 'FT-69 · A synthetic garden', 'FT-9 · Synthetic upkeep']);
  await epic.selectOption('FT-69');
  await form.getByRole('button', { name: 'Save parent' }).click();
  await expect(page.getByTestId('save-note')).toHaveText('Parent epic saved.');
  await expect(panel.locator('[data-rel="parent"]')).toContainText('FT-69');
  await panel.getByTestId('set-parent').click();
  await epic.selectOption({ label: 'No epic' });
  await form.getByRole('button', { name: 'Save parent' }).click();
  await expect(page.getByTestId('save-note')).toHaveText('Parent epic cleared.');
  await expect(panel.locator('[data-rel="parent"]')).toHaveCount(0);
  expect(ops(state).map((o) => [o.op, o.parent])).toEqual([
    ['move', 'FT-69'],
    ['move', null],
  ]);
});

test('every control is at least 44 px, nothing scrolls sideways, and the forms pass axe', async ({ page }) => {
  const { panel } = await openLinks(page);
  await panel.getByTestId('add-link').click();
  await panel.getByRole('searchbox').fill('synthetic');
  const hit = panel.getByRole('list', { name: 'Matches' }).getByRole('button', { name: /FT-28/ });
  await expect(hit).toBeVisible();
  for (const b of await panel.locator('button, input, select').all()) {
    const box = (await b.boundingBox())!;
    expect(Math.min(box.height, box.width)).toBeGreaterThanOrEqual(44);
  }
  expect(await panel.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);
  expect((await new AxeBuilder({ page }).include('#panel').analyze()).violations).toEqual([]);
  await hit.click();
  expect((await new AxeBuilder({ page }).include('#panel').analyze()).violations).toEqual([]);
});
