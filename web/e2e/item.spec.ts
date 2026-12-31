import { readFileSync } from 'node:fs';
import type { Page } from '@playwright/test';
import { expect, openMenu, openShell, test } from './fixtures';
import { mockApi, newRegistry, newState, PNG_HASH, ZIP_HASH } from './mockapi';

// Portal stage 5: the item page at a stable address (/i/FT-1), read only. The
// API is the mock in mockapi.ts (synthetic data); the real route and its
// allowlist are tested in Rust (crates/flynnos-portal-api, crates/flynnosd).

/** The item page itself: on a wide window a ticket opens beside the Tickets list (FT-656), in its own pane. */
const itemArea = (page: Page) => ((page.viewportSize()?.width ?? 0) >= 1100 ? page.locator('[data-ticket-pane]') : page.getByRole('main'));

test('an item address shows the fields as text, with the quiet provenance mark', async ({ page }) => {
  await openShell(page, '/i/FT-1');
  const main = itemArea(page);
  await expect(page.getByRole('heading', { level: 1, name: 'Change the synthetic generator oil' })).toBeVisible();
  await expect(page.getByTestId('item-id')).toHaveText('FT-1');
  // who made it, and from what kind of source: a short mark in the header strip, no banner
  await expect(page.getByTestId('item-prov')).toHaveText('Agent · desk-a');
  await expect(page.getByTestId('item-prov')).toHaveAttribute('data-prov', 'agent');
  await expect(main.locator('[data-field="status"]')).toHaveText('Open');
  await expect(main.locator('[data-field="tags"] .tag')).toHaveText(['generator', 'maintenance']);
  await expect(main.locator('[data-field="steps"]')).toContainText('☑ drain');
  await expect(main.locator('[data-field="steps"]')).toContainText('☐ refill');
  // text that looks like markup is shown as text and never runs
  await expect(main.locator('[data-field="body"]')).toContainText('<b>synthetic</b>');
  await expect(main.locator('[data-field="body"] b, [data-field="body"] img')).toHaveCount(0);
  expect(await page.evaluate(() => (window as unknown as { __pwned?: number }).__pwned)).toBeUndefined();
  await expect(main).not.toContainText('AI generated');
});

test('the history shows who, when and the kind of source for each change', async ({ page }) => {
  await openShell(page, '/i/FT-1');
  await page.getByRole('tab', { name: 'History' }).click();
  const rows = page.getByTestId('history-row');
  await expect(rows).toHaveCount(3);
  await expect(rows.nth(0)).toContainText('Changed: status');
  await expect(rows.nth(0)).toHaveAttribute('data-prov', 'flynn');
  await expect(rows.nth(1)).toContainText('Created');
  await expect(rows.nth(1)).toContainText('Agent, desk-a');
  await expect(rows.nth(1)).toContainText('Found in the synthetic manual');
  await expect(rows.nth(2)).toHaveAttribute('data-prov', 'outside');
  await expect(rows.nth(2)).toContainText('Outside, conn:synthetic');
});

test('connected items are links to their own pages', async ({ page }) => {
  await openShell(page, '/i/FT-1');
  const main = itemArea(page);
  // the parent is also named on the dates line
  await expect(page.getByTestId('item-parent')).toHaveText('FT-9 Synthetic upkeep');
  await page.getByRole('tab', { name: 'Links 4' }).click();
  await expect(main.locator('[data-rel="parent"]')).toContainText('Synthetic upkeep');
  await expect(main.locator('[data-rel="child"]')).toContainText('Buy synthetic filter');
  await expect(main.locator('[data-rel="link"]').last()).toContainText('outside');
  await main.locator('[data-rel="link"]').first().getByRole('link', { name: 'FT-2' }).click();
  await expect(page).toHaveURL(/\/i\/FT-2$/);
  await expect(page.getByRole('heading', { level: 1, name: 'Replace the synthetic porch light' })).toBeVisible();
  await expect(page.getByTestId('item-prov')).toHaveText('Flynn');
  await page.goBack();
  await expect(page).toHaveURL(/\/i\/FT-1$/);
});

test('attached files are links to the download route: shown types open, others are saved', async ({ page }) => {
  await openShell(page, '/i/FT-1');
  await page.getByRole('tab', { name: 'Files 2' }).click();
  const rows = page.getByTestId('attachments').locator('li');
  await expect(rows).toHaveCount(2);
  // an image: opens in a new tab, never in this one
  const open = rows.nth(0).getByTestId('attachment-open');
  await expect(open).toHaveText('wiring diagram.png');
  await expect(open).toHaveAttribute('href', `/api/v1/blob/${PNG_HASH}`);
  await expect(open).toHaveAttribute('target', '_blank');
  await expect(open).toHaveAttribute('rel', /noopener/);
  await expect(rows.nth(0)).toContainText('Synthetic caption');
  await expect(rows.nth(0)).toContainText('Open, image/png, 19 bytes');
  // an archive: a download with its own name
  const save = rows.nth(1).getByTestId('attachment-download');
  await expect(save).toHaveAttribute('href', `/api/v1/blob/${ZIP_HASH}`);
  await expect(save).toHaveAttribute('download', 'parts list.zip');
  await expect(rows.nth(1)).toContainText('Download, application/zip, 2.0 KB');
  const downloading = page.waitForEvent('download');
  await save.click();
  const dl = await downloading;
  // WebKit turns spaces in a suggested name into underscores; the exact name
  // with its space is asserted on the link's download attribute above
  expect(dl.suggestedFilename().replace(/_/g, ' ')).toBe('parts list.zip');
  const path = await dl.path();
  // a browser download never goes through page.route(), so these bytes
  // can only have come from the stand-in server's route for this hash
  // (scripts/serve-dist.mjs): the link points at the download route
  expect(readFileSync(path, 'utf8')).toBe('synthetic zip bytes');
  // the page is still the item page
  await expect(page).toHaveURL(/\/i\/FT-1$/);
});

test('an item with no files says so in its Files tab', async ({ page }) => {
  await openShell(page, '/i/FT-2');
  await expect(page.getByRole('heading', { level: 1, name: 'Replace the synthetic porch light' })).toBeVisible();
  await page.getByRole('tab', { name: 'Files 0' }).click();
  await expect(page.getByRole('tabpanel')).toContainText('No files.');
  await expect(page.getByTestId('attachments')).toHaveCount(0);
});

/** A GET from inside the page, so the mocked API answers (status and the headers that matter). */
async function fetchBlob(page: Page, path: string) {
  return page.evaluate(async (p) => {
    const r = await fetch(p, { credentials: 'same-origin' });
    return {
      status: r.status,
      nosniff: r.headers.get('x-content-type-options'),
      csp: r.headers.get('content-security-policy'),
      cache: r.headers.get('cache-control'),
    };
  }, path);
}

test('the download route answers 404 for an unknown file and 400 for a bad id', async ({ page }) => {
  await openShell(page, '/i/FT-1');
  expect((await fetchBlob(page, `/api/v1/blob/${'9'.repeat(64)}`)).status).toBe(404);
  expect((await fetchBlob(page, '/api/v1/blob/not-a-hash')).status).toBe(400);
  const ok = await fetchBlob(page, `/api/v1/blob/${PNG_HASH}`);
  expect(ok.status).toBe(200);
  expect(ok.nosniff).toBe('nosniff');
  expect(ok.csp).toContain('sandbox');
  expect(ok.cache).toContain('private');
});

test('signed out, a file address is refused', async ({ page }) => {
  await mockApi(page, newState({ signedIn: false }));
  await page.goto('/');
  expect((await fetchBlob(page, `/api/v1/blob/${PNG_HASH}`)).status).toBe(401);
});

test('an id that is not there says not found, plainly', async ({ page }) => {
  await openShell(page, '/i/FT-404');
  await expect(page.getByRole('heading', { name: 'Not found' })).toBeVisible();
  await expect(page.getByTestId('item-missing')).toContainText('FT-404');
  // an address that is not an id shape is the same page, with no request made
  const state = await openShell(page, '/i/nonsense');
  await expect(page.getByRole('heading', { name: 'Not found' })).toBeVisible();
  expect(state.calls.filter((c) => c.includes('/items/'))).toEqual([]);
});

test('a failed read says so and invents nothing', async ({ page }) => {
  await openShell(page, '/i/FT-1', { itemFail: true });
  await expect(page.getByText('Cannot read this item right now')).toBeVisible();
  await expect(itemArea(page)).not.toContainText('generator oil');
});

test('signed out, an item address goes to sign-in and comes back after', async ({ page }) => {
  await page.goto('/i/FT-1');
  await expect(page).toHaveURL(/\/signin$/);
  await expect(page.getByRole('button', { name: 'Sign in with a passkey' })).toBeVisible();
});

test('Find cards link to the item page', async ({ page }) => {
  await openShell(page, '/search');
  await page.getByRole('searchbox', { name: 'Search' }).fill('generator oil');
  const card = page.locator('[data-find-card="FT-1"]');
  await expect(card).toBeVisible();
  await card.locator('[data-find-open]').click();
  await expect(page).toHaveURL(/\/i\/FT-1$/);
  await expect(page.getByTestId('item-id')).toHaveText('FT-1');
});

test('Home digest rows link to the item page', async ({ page }) => {
  await openShell(page, '/');
  await page.getByRole('main').locator('[data-outcome="shipped"]').getByRole('link', { name: 'FT-11' }).click();
  await expect(page).toHaveURL(/\/i\/FT-11$/);
  // the mock has no FT-11: the page says so
  await expect(page.getByRole('heading', { name: 'Not found' })).toBeVisible();
});

// Portal stage 8, photo to fact (FT-292). The mock marks the item with the
// tag as the real route does; the route itself is tested in Rust.

test('an AI-guessed field has a dotted underline and a link to Review; Flynn-written fields have none', async ({ page }) => {
  await openShell(page, '/i/FT-7');
  const main = itemArea(page);
  const guess = main.locator('[data-field="description"] [data-testid="ai-guess"]');
  await expect(guess).toHaveText('Rated 3000 W, model SYN-3000');
  await expect(main.locator('[data-field="description"]')).toHaveAttribute('data-prov', 'agent');
  expect(await guess.evaluate((el) => getComputedStyle(el).textDecorationStyle)).toBe('dotted');
  expect(await guess.evaluate((el) => getComputedStyle(el).textDecorationLine)).toContain('underline');
  // the status was written by Flynn: no mark; tags never carry one
  await expect(main.locator('[data-field="status"] [data-testid="ai-guess"]')).toHaveCount(0);
  await expect(main.locator('[data-testid="ai-guess"]')).toHaveCount(1);
  // accepting or rejecting is the swipe stack's job: the page only points to it
  await expect(page.getByTestId('guess-note').getByRole('link', { name: 'Review' })).toHaveAttribute('href', '/review');
});

test('a field with no label is drawn as unknown, never as Flynn\'s', async ({ page }) => {
  await openShell(page, '/i/FT-8');
  const main = itemArea(page);
  // null and absent labels are both unknown, and both are underlined
  await expect(main.locator('[data-field="description"] [data-testid="unknown-source"]')).toHaveText('Nobody can say who wrote this');
  await expect(main.locator('[data-field="status"] [data-testid="unknown-source"]')).toHaveText('To do');
  await expect(main.locator('[data-testid="ai-guess"]')).toHaveCount(0);
  expect(await main.locator('[data-testid="unknown-source"]').first().evaluate((el) => getComputedStyle(el).textDecorationStyle)).toBe('dotted');
  await expect(page.getByTestId('guess-note')).toBeVisible();
});

test('an item with no guesses shows no guess note and no files', async ({ page }) => {
  await openShell(page, '/i/FT-1');
  await expect(page.getByTestId('item-id')).toHaveText('FT-1');
  await expect(page.getByTestId('guess-note')).toHaveCount(0);
  // FT-2 has no files: none are listed
  await openShell(page, '/i/FT-2');
  await expect(page.getByTestId('item-id')).toHaveText('FT-2');
  await page.getByRole('tab', { name: 'Files 0' }).click();
  await expect(page.getByTestId('attachments')).toHaveCount(0);
});

test('Read this for me is offered on photos and PDFs only, and marks the item through the API', async ({ page }) => {
  const state = await openShell(page, '/i/FT-7');
  const main = itemArea(page);
  await page.getByRole('tab', { name: 'Files 3' }).click();
  await expect(main.locator('[data-attachment="LK-1"]')).toContainText('plate.jpg');
  await expect(main.locator('[data-attachment="LK-1"]')).toContainText('Open, image/jpeg, 200.0 KB');
  // the same row is the download link: a shown type opens in a new tab, others are saved
  await expect(main.locator('[data-attachment="LK-1"]').getByTestId('attachment-open')).toHaveAttribute('href', `/api/v1/blob/${'a'.repeat(64)}`);
  await expect(main.locator('[data-attachment="LK-3"]').getByTestId('attachment-download')).toHaveAttribute('download', 'backup.zip');
  await expect(main.locator('[data-attachment="LK-3"]')).toContainText('Download, application/zip, 512 bytes');
  await expect(main.locator('[data-attachment="LK-2"]').getByRole('button', { name: 'Read this for me' })).toBeVisible();
  // a zip is not something Claude can read
  await expect(main.locator('[data-attachment="LK-3"]').getByRole('button', { name: 'Read this for me' })).toHaveCount(0);

  await main.locator('[data-attachment="LK-1"]').getByRole('button', { name: 'Read this for me' }).click();
  await expect(page.getByTestId('mark-note')).toContainText('Marked');
  expect(state.readMeLog).toHaveLength(1);
  expect(state.readMeLog[0]!.id).toBe('FT-7');
  // the page sends the blob id in full; the answer's own shape is the bare hash
  expect(state.readMeLog[0]!.blob).toBe(`blob:sha256:${'a'.repeat(64)}`);
  expect(state.readMeLog[0]!.key).toMatch(/^portal-readme-/);
  // the page re-reads the item: it now carries the tag, and the buttons are gone
  await expect(main.locator('[data-field="tags"] .tag')).toHaveText(['generator', 'read-me']);
  await expect(page.getByTestId('marked')).toHaveCount(2);
  await expect(main.getByRole('button', { name: 'Read this for me' })).toHaveCount(0);
});

test('a refused or failed mark says so and shows nothing as marked', async ({ page }) => {
  const state = await openShell(page, '/i/FT-7', { readMeRefuse: { status: 422, error: 'nothing_to_read' } });
  const main = itemArea(page);
  await page.getByRole('tab', { name: 'Files 3' }).click();
  await main.locator('[data-attachment="LK-2"]').getByRole('button', { name: 'Read this for me' }).click();
  await expect(page.getByTestId('mark-note')).toContainText('Only a photo or a PDF can be read.');
  await expect(page.getByTestId('mark-note')).toHaveAttribute('data-ok', 'false');
  await expect(page.getByTestId('marked')).toHaveCount(0);
  await expect(main.locator('[data-field="tags"] .tag')).toHaveText(['generator']);
  // a server error: it is not known whether it was written, and the button is there to try again
  state.readMeRefuse = { status: 500, error: 'internal' };
  await main.locator('[data-attachment="LK-2"]').getByRole('button', { name: 'Read this for me' }).click();
  await expect(page.getByTestId('mark-note')).toContainText('it is not known whether it was marked');
  await expect(main.locator('[data-attachment="LK-2"]').getByRole('button', { name: 'Read this for me' })).toBeEnabled();
  expect(state.readMeLog).toHaveLength(2);
  // each try has its own key
  expect(new Set(state.readMeLog.map((l) => l.key)).size).toBe(2);
});

// Portal stage 2A (FT-542): a ticket is edited on its own page. Every save is
// one command (plan, then apply) pinned to the version the page read; the
// mock checks the version as the server does. Every test here runs at 1440 px
// and at 390 px (the projects in playwright.config.ts).

/** The page never scrolls sideways (on a phone the editor stays inside the screen). */
async function noSidewaysScroll(page: Page) {
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth + 1)).toBe(true);
}

/** The first op of each plan the page sent, in order. */
const planned = (commands: Record<string, unknown>[]) =>
  commands.filter((c) => c.mode === 'plan').map((c) => (c.ops as Record<string, unknown>[])[0]);

test('a field is edited in place and saved as one pinned command', async ({ page }) => {
  const state = await openShell(page, '/i/FT-1');
  const main = itemArea(page);
  await expect(main.locator('[data-field="status"]')).toHaveText('Open');
  await main.getByRole('button', { name: 'Edit Status' }).click();
  // the choices are the kind's statuses, from the registry
  const pick = main.getByRole('combobox', { name: 'Status' });
  // shown as words, stored as codes; one empty choice
  await expect(pick.locator('option')).toHaveText(['(not set)', 'Open', 'Doing', 'Done']);
  await noSidewaysScroll(page);
  // a pick list saves on the choice itself: no Save button (FT-662)
  await expect(main.getByRole('button', { name: 'Save', exact: true })).toHaveCount(0);
  await pick.selectOption('doing');
  await expect(page.getByTestId('save-note')).toHaveText('Saved.');
  await expect(main.locator('[data-field="status"]')).toHaveText('Doing');
  await expect(main.getByTestId('item-version')).toHaveAttribute('data-version', 'v:3');
  expect(planned(state.commands)).toEqual([{ op: 'update', id: 'FT-1', expected_version: 'v:2', set: { status: 'doing' } }]);
  expect(state.commands.filter((c) => c.mode === 'apply')).toHaveLength(1);
});

test('the title (a click on it) and the description are edited in place; the description is Markdown', async ({ page }) => {
  const state = await openShell(page, '/i/FT-1');
  const main = itemArea(page);
  await main.getByRole('heading', { level: 1 }).click();
  await main.getByRole('textbox', { name: 'Title' }).fill('Change the synthetic generator oil today');
  await main.getByRole('textbox', { name: 'Title' }).press('Enter');
  await expect(page.getByRole('heading', { level: 1, name: 'Change the synthetic generator oil today' })).toBeVisible();

  await main.getByRole('button', { name: 'Edit description' }).click();
  await main.getByRole('textbox', { name: 'Description' }).fill('Use **synthetic** oil');
  await noSidewaysScroll(page);
  await main.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(main.locator('[data-field="body"] strong')).toHaveText('synthetic');
  expect(planned(state.commands)).toEqual([
    { op: 'update', id: 'FT-1', expected_version: 'v:2', set: { title: 'Change the synthetic generator oil today' } },
    { op: 'update', id: 'FT-1', expected_version: 'v:3', set: { body: 'Use **synthetic** oil' } },
  ]);
});

test('Cancel writes nothing, and a field nobody set is offered to add', async ({ page }) => {
  const state = await openShell(page, '/i/FT-2');
  const main = itemArea(page);
  await main.getByRole('heading', { level: 1 }).click();
  await main.getByRole('textbox', { name: 'Title' }).fill('something else');
  await main.getByRole('button', { name: 'Cancel' }).click();
  await expect(page.getByRole('heading', { level: 1, name: 'Replace the synthetic porch light' })).toBeVisible();
  expect(state.commands).toHaveLength(0);
  // FT-2 has no status yet: it is offered to add, never drawn as an empty value
  await expect(main.locator('[data-field="status"]')).toHaveCount(0);
  await page.getByTestId('add-fields').getByRole('button', { name: '＋ Add field' }).click();
  await page.getByTestId('add-fields').getByRole('button', { name: 'Add Status' }).click();
  await main.getByRole('combobox', { name: 'Status' }).selectOption('doing');
  await expect(main.locator('[data-field="status"]')).toHaveText('Doing');
  await expect(page.getByTestId('add-fields')).toHaveCount(0);
});

test('a version conflict reloads the ticket, says so in one line and keeps what was typed', async ({ page }) => {
  const state = await openShell(page, '/i/FT-2');
  const main = itemArea(page);
  await expect(page.getByRole('heading', { level: 1, name: 'Replace the synthetic porch light' })).toBeVisible();
  // someone else changes the ticket after the page read it
  const d = state.detail['FT-2'] as { v: string; title: string; fields: { name: string; value: unknown }[] };
  d.v = 'v:5';
  d.title = 'Replace the synthetic porch light (newer)';
  d.fields[0]!.value = d.title;

  await main.getByRole('heading', { level: 1 }).click();
  await main.getByRole('textbox', { name: 'Title' }).fill('Replace the porch light today');
  await main.getByRole('button', { name: 'Save', exact: true }).click();
  const note = page.getByTestId('save-note');
  await expect(note).toHaveAttribute('data-state', 'conflict');
  await expect(note).toContainText('Someone else changed this ticket');
  await expect(note).toContainText('nothing of yours was saved');
  // the other writer's value is named, so saving again is not a blind overwrite
  await expect(note).toContainText('Now: Replace the synthetic porch light (newer)');
  // the page shows the newer version; what was typed is still in the box
  await expect(main.getByTestId('item-version')).toHaveAttribute('data-version', 'v:5');
  await expect(main.getByRole('textbox', { name: 'Title' })).toHaveValue('Replace the porch light today');
  expect(state.commands.filter((c) => c.mode === 'apply')).toHaveLength(0);
  // saving again writes it, pinned to the version the page now shows
  await main.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(page.getByRole('heading', { level: 1, name: 'Replace the porch light today' })).toBeVisible();
  expect(planned(state.commands).at(-1)!.expected_version).toBe('v:5');
});

test('a refused save says so plainly and writes nothing', async ({ page }) => {
  const state = await openShell(page, '/i/FT-1', { planRefuse: { status: 422, error: 'invalid_argument' } });
  const main = itemArea(page);
  await main.getByLabel('Add a tag', { exact: true }).fill('oil');
  await main.getByLabel('Add a tag', { exact: true }).press('Enter');
  await expect(page.getByTestId('save-note')).toHaveAttribute('data-state', 'failed');
  await expect(page.getByTestId('save-note')).toContainText('Nothing was saved.');
  expect(state.commands.filter((c) => c.mode === 'apply')).toHaveLength(0);
  // tags are sent as a list
  expect(planned(state.commands)[0]!.set).toEqual({ tags: ['generator', 'maintenance', 'oil'] });
  // the chips still show what the server holds
  await expect(main.locator('[data-field="tags"] .tag')).toHaveText(['generator', 'maintenance']);
});

test('regression_2010_the header shows no version, and waiting_on naming the owner reads "you"', async ({ page }) => {
  const state = await openShell(page, '/i/FT-25');
  const fields = (state.detail['FT-25'] as { fields: { name: string; value: unknown }[] }).fields;
  fields.find((f) => f.name === 'waiting_on')!.value = 'flynn';
  await page.reload();
  await expect(page.getByTestId('fields').locator('[data-field="waiting_on"]')).toHaveText('you');
  await expect(page.getByTestId('item-version')).toBeHidden();
});

test('regression_2010_a refused status closes its list and the line carries no ticket id', async ({ page }) => {
  await openShell(page, '/i/FT-1', { planRefuse: { status: 422, error: 'invalid_argument', problems: ['FT-1: a synthetic rule says no.'] } });
  const main = itemArea(page);
  await main.getByRole('button', { name: 'Edit Status' }).click();
  await main.getByRole('combobox', { name: 'Status' }).selectOption('doing');
  await expect(page.getByTestId('save-note')).toHaveText('The server refused it: a synthetic rule says no. Nothing was saved.');
  await expect(main.getByRole('combobox', { name: 'Status' })).toHaveCount(0);
  await expect(main.locator('[data-field="status"]')).toHaveText('Open');
});

test('a comment is added through the command route and shown under the ticket', async ({ page }) => {
  const state = await openShell(page, '/i/FT-1');
  const main = itemArea(page);
  // the Activity tab holds the comments, oldest first, and the status changes as small lines
  await expect(page.getByTestId('comment')).toHaveCount(0);
  await expect(page.getByTestId('status-change')).toHaveCount(1);
  const add = main.getByRole('button', { name: 'Comment', exact: true });
  await expect(add).toBeDisabled();
  await main.getByRole('textbox', { name: 'Add a comment' }).fill('Drained the synthetic oil');
  await add.click();
  const rows = page.getByTestId('comment');
  await expect(rows).toHaveCount(1);
  await expect(rows.first()).toContainText('Drained the synthetic oil');
  await expect(rows.first()).toHaveAttribute('data-prov', 'flynn');
  await expect(main.getByRole('textbox', { name: 'Add a comment' })).toHaveValue('');
  await noSidewaysScroll(page);
  const sent = state.commands.at(-1)!;
  expect(sent.mode).toBe('apply');
  expect(sent.plan_id).toBeUndefined();
  expect(sent.ops).toEqual([{ op: 'comment', id: 'FT-1', body: 'Drained the synthetic oil' }]);
});

test('Close and Reopen each send one pinned command and show the result', async ({ page }) => {
  const state = await openShell(page, '/i/FT-2');
  const main = itemArea(page);
  const toggle = page.getByTestId('close-toggle');
  await expect(toggle).toHaveText('Close ticket');
  await expect(page.getByTestId('closed-chip')).toHaveCount(0);
  await toggle.click();
  await expect(page.getByTestId('save-note')).toHaveText('Closed.');
  await expect(page.getByTestId('closed-chip')).toBeVisible();
  await expect(toggle).toHaveText('Reopen');
  await toggle.click();
  await expect(page.getByTestId('save-note')).toHaveText('Reopened.');
  await expect(page.getByTestId('closed-chip')).toHaveCount(0);
  await expect(toggle).toHaveText('Close ticket');
  expect(planned(state.commands)).toEqual([
    { op: 'close', id: 'FT-2', expected_version: 'v:1' },
    { op: 'reopen', id: 'FT-2', expected_version: 'v:2' },
  ]);
  await expect(main.getByTestId('item-version')).toHaveAttribute('data-version', 'v:3');
});

// FT-657: the ticket detail layout. A header strip on one line, the title
// (click to edit, wraps in full), one line of dates and parent, a question's
// answer card, the set fields in a grid (two columns in a wide box, one on a
// phone), tabs and a comment box pinned to the bottom.

test('the header strip names the kind, who made it, a claim, the save state and the version', async ({ page }) => {
  await openShell(page, '/i/FT-25');
  await expect(page.getByTestId('item-id')).toHaveText('FT-25');
  await expect(page.getByTestId('item-prov')).toHaveText('Agent · claude');
  await expect(page.getByTestId('claim-chip')).toContainText(/^claude · until \d{1,2}:\d{2}/);
  await expect(page.getByTestId('save-state')).toHaveText('● Saved');
  await expect(page.getByRole('main').getByTestId('item-version')).toHaveAttribute('data-version', 'v:4');
  await expect(page.getByTestId('close-toggle')).toHaveText('Close ticket');
  // a ticket nobody holds shows no claim
  await openShell(page, '/i/FT-1');
  await expect(page.getByTestId('item-id')).toHaveText('FT-1');
  await expect(page.getByTestId('claim-chip')).toHaveCount(0);
});

test('a question shows its choices and the AI pick; a pick enables the passkey answer button', async ({ page }) => {
  const state = await openShell(page, '/i/FT-25');
  const card = page.getByTestId('question-card');
  await expect(card.getByRole('heading', { name: 'Question · your answer needed' })).toBeVisible();
  await expect(card.getByTestId('choice')).toHaveCount(2);
  await expect(card.getByTestId('choice').first()).toContainText('A. Pair the synthetic battery locally');
  await expect(card.getByTestId('recommendation')).toContainText('A: stays local when the line is down');
  // nothing is picked yet: the answer button waits, and says why
  const answer = card.getByTestId('answer-passkey');
  await expect(answer).toHaveText('Answer with Face ID / Touch ID');
  await expect(answer).toBeDisabled();
  await expect(card.getByTestId('your-pick')).toHaveText('Pick an answer first.');
  const picks = card.getByRole('button', { name: 'Pick →' });
  await expect(picks).toHaveCount(2);
  await expect(picks.first()).toBeEnabled();
  // a pick is shown clearly, and can be changed
  await picks.first().click();
  await expect(card.getByTestId('choice').first()).toHaveAttribute('data-picked', 'true');
  await expect(card.getByTestId('choice').nth(1)).toHaveAttribute('data-picked', 'false');
  await expect(card.getByTestId('your-pick')).toHaveText('Your answer: Pair the synthetic battery locally');
  await expect(answer).toBeEnabled();
  await card.getByRole('button', { name: 'Pick →' }).click();
  await expect(card.getByTestId('choice').nth(1)).toHaveAttribute('data-picked', 'true');
  await expect(card.getByTestId('your-pick')).toHaveText('Your answer: Keep synthetic cloud polling');
  // a pick alone writes nothing: the passkey check is what answers
  expect(state.ownerApplied).toEqual([]);
  // the card holds the choices: they are not repeated in the fields
  await expect(page.getByTestId('fields').locator('[data-field="choices"]')).toHaveCount(0);
  expect(state.commands).toHaveLength(0);
  // a task has no card
  await openShell(page, '/i/FT-1');
  await expect(page.getByTestId('item-id')).toHaveText('FT-1');
  await expect(page.getByTestId('question-card')).toHaveCount(0);
});

test('only set fields are shown: status a pill, priority a dot, tags chips, an agent guess underlined', async ({ page }) => {
  await openShell(page, '/i/FT-25');
  const fields = page.getByTestId('fields');
  await expect(fields.locator('[data-field="status"]')).toHaveText('Asked');
  await expect(fields.locator('[data-field="status"]')).toHaveAttribute('data-tone', 'waiting');
  await expect(fields.locator('[data-field="priority"]')).toHaveAttribute('data-tone', 'high');
  await expect(fields.locator('[data-field="tags"] .tag')).toHaveText(['battery', 'synthetic']);
  await expect(fields.locator('[data-field="waiting_on"]')).toHaveText('you');
  // the category shows its label, the area's label first and muted; the stored code is not drawn
  await expect(fields.locator('[data-field="category"] [data-testid="ai-guess"]')).toHaveText('Synthetic Power');
  await expect(fields.locator('[data-field="category"] [data-testid="category-area"]')).toHaveText('Synthetic ›');
  await expect(fields.locator('[data-field="category"]')).not.toContainText('synthetic.power');
  await expect(fields.locator('[data-field="due"]')).toHaveText('2026-01-15');
  // a field nobody set is not drawn
  await expect(fields.locator('[data-field="start"]')).toHaveCount(0);
  // the description sits under the grid, as Markdown
  await expect(page.locator('[data-field="body"] strong')).toHaveText('synthetic');
  // two columns in a wide box, one on a phone
  // the Kind comes first (FT-664), so it shares the first row with the status
  const cellOf = async (name: string) => (await fields.locator('.prop', { has: page.locator(`[data-field="${name}"]`) }).boundingBox())!;
  const [kind, status] = [await cellOf('kind'), await cellOf('status')];
  if (page.viewportSize()!.width >= 768) expect(Math.abs(kind.y - status.y)).toBeLessThan(4);
  else expect(status.y).toBeGreaterThan(kind.y + 20);
});

test("activity lists comments oldest first, Flynn's tinted, with status changes as small lines", async ({ page }) => {
  await openShell(page, '/i/FT-25');
  await expect(page.getByRole('tab', { name: 'Activity 3' })).toHaveAttribute('aria-selected', 'true');
  const comments = page.getByTestId('comment');
  await expect(comments).toHaveCount(2);
  await expect(comments.nth(0)).toContainText('Moved the synthetic box off the charger.');
  await expect(comments.nth(0)).toHaveClass(/owner/);
  await expect(comments.nth(1)).toContainText('Agent · claude');
  await expect(comments.nth(1)).not.toHaveClass(/owner/);
  await expect(page.getByTestId('status-change')).toContainText('status changed · claude');
  // the tabs: arrow keys move along them
  await page.getByRole('tab', { name: 'Activity 3' }).focus();
  await page.keyboard.press('ArrowRight');
  await expect(page.getByRole('tab', { name: 'Links 1' })).toHaveAttribute('aria-selected', 'true');
  await expect(page.getByRole('tabpanel').locator('[data-rel="parent"]')).toContainText('Synthetic upkeep');
});

test('a run of agent entries folds into one line that opens on click or Enter; Flynn never folds', async ({ page }) => {
  await openShell(page, '/i/FT-26');
  const area = itemArea(page);
  await expect(area.getByRole('tab', { name: 'Activity 7' })).toHaveAttribute('aria-selected', 'true');
  const run = area.getByTestId('agent-run');
  await expect(run).toHaveCount(1);
  const line = run.getByRole('button');
  await expect(line).toContainText('claude · 4 updates');
  await expect(line).toHaveAttribute('aria-expanded', 'false');
  // folded: Flynn's two comments and the single desk-a comment show; claude's run does not
  const comments = area.getByTestId('comment');
  await expect(comments).toHaveCount(3);
  await expect(comments.nth(0)).toHaveClass(/owner/);
  await expect(comments.nth(1)).toHaveClass(/owner/);
  await expect(comments.nth(2)).toContainText('Synthetic pump runs again.');
  await expect(area.getByTestId('status-change')).toHaveCount(0);
  // a click opens it, in order, inside the run
  await line.click();
  await expect(line).toHaveAttribute('aria-expanded', 'true');
  await expect(run.getByTestId('comment')).toHaveCount(3);
  await expect(run.getByTestId('status-change')).toHaveCount(1);
  await expect(run.getByTestId('comment').nth(2)).toContainText('Ordered a synthetic spare switch.');
  // Enter closes it again
  await line.focus();
  await page.keyboard.press('Enter');
  await expect(line).toHaveAttribute('aria-expanded', 'false');
  await expect(area.getByTestId('comment')).toHaveCount(3);
});

test('the newest agent run stays open when it is the last thing on the page', async ({ page }) => {
  await openShell(page, '/i/FT-25');
  const line = itemArea(page).getByTestId('agent-run').getByRole('button');
  await expect(line).toContainText('claude · 2 updates');
  await expect(line).toHaveAttribute('aria-expanded', 'true');
  await expect(itemArea(page).getByTestId('comment').nth(1)).toContainText('Read the synthetic packs again.');
});

test('the title wraps in full, and the comment box sits at the bottom of the screen', async ({ page }) => {
  await openShell(page, '/i/FT-25');
  const h1 = page.getByRole('heading', { level: 1, name: 'Synthetic battery setup: pair locally or keep cloud polling' });
  await expect(h1).toBeVisible();
  expect(await h1.evaluate((el) => getComputedStyle(el).textOverflow)).not.toBe('ellipsis');
  expect(await h1.evaluate((el) => el.scrollWidth <= el.clientWidth + 1)).toBe(true);
  const vh = page.viewportSize()!.height;
  const b = (await page.getByRole('button', { name: 'Comment', exact: true }).boundingBox())!;
  expect(b.y + b.height).toBeGreaterThan(vh - 90);
  expect(b.y + b.height).toBeLessThanOrEqual(vh);
  // a short ticket too: the box is at the bottom, not right under the last line
  await openShell(page, '/i/FT-2');
  await expect(page.getByTestId('item-id')).toHaveText('FT-2');
  const b2 = (await page.getByRole('button', { name: 'Comment', exact: true }).boundingBox())!;
  expect(b2.y + b2.height).toBeGreaterThan(vh - 90);
  await noSidewaysScroll(page);
});

test('in a box of its own height the detail scrolls inside it with the comment box pinned', async ({ page }) => {
  await openShell(page, '/i/FT-25');
  await expect(page.getByTestId('item-id')).toHaveText('FT-25');
  // stand in for the desktop split's right pane: a 420 px tall box around the detail
  await page.getByTestId('item-detail').evaluate((el) => {
    const pane = document.createElement('div');
    pane.style.cssText = 'height:420px;display:flex;flex-direction:column;';
    el.parentElement!.insertBefore(pane, el);
    pane.appendChild(el);
  });
  const detail = page.getByTestId('item-detail');
  const d = (await detail.boundingBox())!;
  expect(Math.round(d.height)).toBeLessThanOrEqual(421);
  const c = (await page.getByRole('button', { name: 'Comment', exact: true }).boundingBox())!;
  expect(c.y + c.height).toBeLessThanOrEqual(d.y + d.height + 1);
  expect(c.y + c.height).toBeGreaterThan(d.y + d.height - 80);
  // the content scrolls inside the box, not the page
  expect(await detail.locator('.scroll').evaluate((el) => el.scrollHeight > el.clientHeight)).toBe(true);
});

// FT-662..665: the ticket pane after Flynn's first use of it.

/** The synthetic registry with a bug kind and a priority list that has its own "none" code. */
function registryWithBug() {
  const r = newRegistry();
  const task = r.kinds.find((k) => k.name === 'task')!;
  task.fields = [...task.fields, { name: 'priority', type: 'select', required: false, options: ['none', 'low', 'normal', 'high'] }];
  r.kinds.push({
    name: 'bug',
    prefix: 'FT',
    label: 'Bugs',
    singular: 'bug',
    accent: 'down',
    default_view: 'table',
    // the page skips a kind with no view it can draw, as it does with the server's registry
    views: task.views,
    fields: [
      { name: 'subject', type: 'text', required: true },
      { name: 'status', type: 'select', required: false, options: ['new', 'fixing', 'fixed'] },
    ],
  });
  return r;
}

test('moving to another ticket starts clean: no note, editor, draft or closed state carried over', async ({ page }) => {
  await openShell(page, '/i/FT-1');
  const area = itemArea(page);
  await expect(page.getByTestId('item-id')).toHaveText('FT-1');
  await area.getByRole('textbox', { name: 'Add a comment' }).fill('A synthetic draft for FT-1 only');
  await page.getByTestId('close-toggle').click();
  await expect(page.getByTestId('save-note')).toHaveText('Closed.');
  await expect(page.getByTestId('closed-chip')).toBeVisible();
  // to FT-2 through a link inside the same page (in the split, the same pane)
  await area.getByRole('tab', { name: /^Links/ }).click();
  await area.locator('[data-rel="link"]').first().getByRole('link', { name: 'FT-2' }).click();
  await expect(page.getByTestId('item-id')).toHaveText('FT-2');
  await expect(page.getByTestId('closed-chip')).toHaveCount(0);
  await expect(page.getByTestId('save-note')).toHaveCount(0);
  await expect(page.getByTestId('close-toggle')).toHaveText('Close ticket');
  await expect(area.getByRole('tab', { name: /^Activity/ })).toHaveAttribute('aria-selected', 'true');
  await expect(area.getByRole('textbox', { name: 'Add a comment' })).toHaveValue('');
  // and back: FT-1 is closed (the server says so), with no stale note; Reopen works
  await page.goBack();
  await expect(page.getByTestId('item-id')).toHaveText('FT-1');
  await expect(page.getByTestId('closed-chip')).toBeVisible();
  await expect(page.getByTestId('save-note')).toHaveCount(0);
  await page.getByTestId('close-toggle').click();
  await expect(page.getByTestId('save-note')).toHaveText('Reopened.');
  await expect(page.getByTestId('closed-chip')).toHaveCount(0);
  await area.getByRole('tab', { name: /^Links/ }).click();
  await area.locator('[data-rel="link"]').first().getByRole('link', { name: 'FT-2' }).click();
  await expect(page.getByTestId('item-id')).toHaveText('FT-2');
  await expect(page.getByTestId('save-note')).toHaveCount(0);
  await expect(page.getByTestId('closed-chip')).toHaveCount(0);
});

test('an open editor does not follow Flynn to the next ticket', async ({ page }) => {
  await openShell(page, '/i/FT-1');
  const area = itemArea(page);
  // a half-typed tag (not added: no Enter or comma) stays with its ticket too
  await area.getByLabel('Add a tag', { exact: true }).fill('half-typed');
  await area.getByRole('heading', { level: 1 }).click();
  await expect(area.getByRole('textbox', { name: 'Title' })).toBeVisible();
  await page.getByTestId('item-parent').click();
  await expect(page).toHaveURL(/\/i\/FT-9$/);
  await page.goBack();
  await expect(page.getByTestId('item-id')).toHaveText('FT-1');
  await expect(area.getByRole('textbox', { name: 'Title' })).toHaveCount(0);
  await expect(area.getByLabel('Add a tag', { exact: true })).toHaveValue('');
});

test('a change on the ticket shows on its list row too', async ({ page }) => {
  await openShell(page, '/views?kind=task');
  const split = (page.viewportSize()?.width ?? 0) >= 1100;
  const row = page.locator('[data-ticket="FT-1"]');
  await expect(row).toContainText('open');
  await row.click();
  await expect(page).toHaveURL(/\/i\/FT-1$/);
  const area = itemArea(page);
  await area.getByRole('button', { name: 'Edit Status' }).click();
  await area.getByRole('combobox', { name: 'Status' }).selectOption('doing');
  await expect(area.locator('[data-field="status"]')).toHaveText('Doing');
  // in the split the row beside the pane changes at once; narrower, the list shows it on the way back
  if (!split) await page.goBack();
  await expect(row).toContainText('doing');
});

test('a success line goes away on its own; a refusal stays', async ({ page }) => {
  await openShell(page, '/i/FT-1');
  const area = itemArea(page);
  await area.getByRole('textbox', { name: 'Add a comment' }).fill('Synthetic oil is in');
  await area.getByRole('button', { name: 'Comment', exact: true }).click();
  const note = page.getByTestId('save-note');
  await expect(note).toHaveText('Comment added.');
  await expect(note).toHaveCount(0, { timeout: 10_000 });
});

test('a refused save keeps its line until the next action', async ({ page }) => {
  await openShell(page, '/i/FT-1', { planRefuse: { status: 422, error: 'invalid_argument' } });
  const area = itemArea(page);
  await area.getByRole('button', { name: 'Remove tag maintenance' }).click();
  await expect(page.getByTestId('save-note')).toHaveAttribute('data-state', 'failed');
  await page.waitForTimeout(5000);
  await expect(page.getByTestId('save-note')).toHaveAttribute('data-state', 'failed');
});

test('buttons are sized to their words; a finger gets 44 px', async ({ page }) => {
  await openShell(page, '/i/FT-1');
  const close = (await page.getByTestId('close-toggle').boundingBox())!;
  const comment = (await itemArea(page).getByRole('button', { name: 'Comment', exact: true }).boundingBox())!;
  if ((page.viewportSize()?.width ?? 0) >= 1100) {
    expect(close.height).toBeLessThan(40);
    expect(close.width).toBeLessThan(140);
    expect(comment.height).toBeLessThan(40);
  } else {
    expect(close.height).toBeGreaterThanOrEqual(44);
    expect(comment.height).toBeGreaterThanOrEqual(44);
  }
});

test('the description is a card, and a ticket without one offers to add it', async ({ page }) => {
  const state = await openShell(page, '/i/FT-2');
  const area = itemArea(page);
  const desc = page.getByTestId('description');
  await expect(desc.getByRole('heading', { name: 'Description' })).toBeVisible();
  expect(await desc.evaluate((el) => getComputedStyle(el).borderTopWidth)).toBe('1px');
  expect(await desc.evaluate((el) => getComputedStyle(el).backgroundColor)).not.toBe('rgba(0, 0, 0, 0)');
  // not hidden under Add field
  await page.getByTestId('add-fields').getByRole('button', { name: '＋ Add field' }).click();
  const menu = page.getByTestId('add-menu');
  await expect(menu.getByRole('button')).toHaveText(['Status']);
  // the menu reads as a menu: it floats on its own panel
  expect(await menu.evaluate((el) => getComputedStyle(el).position)).toBe('absolute');
  await page.keyboard.press('Escape');
  await desc.getByRole('button', { name: 'Add a description' }).click();
  await area.getByRole('textbox', { name: 'Description' }).fill('A **synthetic** note');
  await area.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(desc.locator('[data-field="body"] strong')).toHaveText('synthetic');
  expect(planned(state.commands)).toEqual([{ op: 'update', id: 'FT-2', expected_version: 'v:1', set: { body: 'A **synthetic** note' } }]);
});

test('on an epic with many children the tabs stay on screen on every tab', async ({ page }) => {
  await openShell(page, '/i/FT-70');
  await expect(page.getByTestId('item-id')).toHaveText('FT-70');
  // a pane of its own height, as the desktop split gives it
  await page.getByTestId('item-detail').evaluate((el) => {
    const pane = document.createElement('div');
    pane.style.cssText = 'height:420px;display:flex;flex-direction:column;';
    el.parentElement!.insertBefore(pane, el);
    pane.appendChild(el);
  });
  const tabs = page.getByRole('tablist', { name: 'Ticket sections' });
  for (const name of [/^Links/, /^Files/, /^History/, /^Activity/, /^Links/]) {
    await tabs.getByRole('tab', { name }).click();
    const box = (await tabs.boundingBox())!;
    expect(box.height).toBeGreaterThan(30);
    await expect(tabs.getByRole('tab', { name: /^History/ })).toBeVisible();
  }
  // the children have their own section above the tabs, not rows under Links (N12)
  await expect(page.getByTestId('child-row')).toHaveCount(30);
  await expect(page.getByTestId('children-count')).toHaveText('0 of 30 done');
  await expect(page.getByRole('tabpanel').locator('[data-rel="child"]')).toHaveCount(0);
});

test('codes read as words: status, priority and kind; the category area has its space', async ({ page }) => {
  await openShell(page, '/i/FT-25');
  const fields = page.getByTestId('fields');
  await expect(fields.locator('[data-field="status"]')).toHaveText('Asked');
  await expect(fields.locator('[data-field="status"]')).toHaveAttribute('data-code', 'asked');
  await expect(fields.locator('[data-field="priority"]')).toHaveText('High');
  await expect(fields.locator('[data-field="kind"]')).toHaveText('Question');
  await expect(fields.locator('[data-field="category"]')).toHaveText('Synthetic › Synthetic Power');
});

test('a list with its own none code offers one None, and saves on the choice', async ({ page }) => {
  const state = await openShell(page, '/i/FT-1', { registry: registryWithBug() });
  const area = itemArea(page);
  await page.getByTestId('add-fields').getByRole('button', { name: '＋ Add field' }).click();
  await page.getByTestId('add-menu').getByRole('button', { name: 'Add Priority' }).click();
  const pick = area.getByRole('combobox', { name: 'Priority' });
  await expect(pick.locator('option')).toHaveText(['None', 'Low', 'Normal', 'High']);
  await pick.selectOption('high');
  await expect(area.locator('[data-field="priority"]')).toHaveText('High');
  expect(planned(state.commands).at(-1)).toEqual({ op: 'update', id: 'FT-1', expected_version: 'v:2', set: { priority: 'high' } });
});

test('Escape on a pick list cancels and writes nothing', async ({ page }) => {
  const state = await openShell(page, '/i/FT-1');
  const area = itemArea(page);
  await area.getByRole('button', { name: 'Edit Status' }).click();
  await area.getByRole('combobox', { name: 'Status' }).press('Escape');
  await expect(area.getByRole('combobox', { name: 'Status' })).toHaveCount(0);
  expect(state.commands).toHaveLength(0);
});

test('the kind is a field: picked from the ticket kinds and saved as one pinned update', async ({ page }) => {
  const state = await openShell(page, '/i/FT-26', { registry: registryWithBug() });
  const area = itemArea(page);
  const cell = page.getByTestId('kind-cell');
  await expect(cell.locator('[data-field="kind"]')).toHaveText('Task');
  await cell.getByRole('button', { name: 'Edit Kind' }).click();
  const pick = cell.getByRole('combobox', { name: 'Kind' });
  // the kinds with the ticket's own prefix, as words; no empty choice
  await expect(pick.locator('option')).toHaveText(['Task', 'Epic', 'Bug']);
  await pick.selectOption('bug');
  // the server moves a status the new kind lacks; the page says so plainly
  await expect(cell.getByTestId('save-note')).toHaveText('Saved. Status is now New: a bug has no Doing.');
  await expect(cell.locator('[data-field="kind"]')).toHaveText('Bug');
  await expect(area.locator('[data-field="status"]')).toHaveText('New');
  expect(planned(state.commands)).toEqual([{ op: 'update', id: 'FT-26', expected_version: 'v:2', set: { kind: 'bug' } }]);
});

test('a kind change the server refuses shows its own words and writes nothing', async ({ page }) => {
  const state = await openShell(page, '/i/FT-1', { registry: registryWithBug() });
  const cell = page.getByTestId('kind-cell');
  await cell.getByRole('button', { name: 'Edit Kind' }).click();
  await cell.getByRole('combobox', { name: 'Kind' }).selectOption('bug');
  const note = cell.getByTestId('save-note');
  await expect(note).toHaveAttribute('data-state', 'failed');
  await expect(note).toHaveText('The server refused it: child FT-3 is a task, which cannot sit under a bug; move it first. Nothing was saved.');
  expect(state.commands.filter((c) => c.mode === 'apply')).toHaveLength(0);
});

test('a kind change refused for a hidden category says to pick another category first', async ({ page }) => {
  const state = await openShell(page, '/i/FT-27', { registry: registryWithBug() });
  // the ticket's category is hidden: its label is sent, but it is not one to pick
  (state.detail['FT-27'] as { category_labels: Record<string, string> }).category_labels = { synthetic: 'Synthetic' };
  await page.reload();
  state.planRefuse = { status: 422, error: 'illegal_state', problems: ["FT-27: A ticket's category is unsorted or a category in @categories that is not archived."] };
  const cell = page.getByTestId('kind-cell');
  await cell.getByRole('button', { name: 'Edit Kind' }).click();
  await cell.getByRole('combobox', { name: 'Kind' }).selectOption('bug');
  await expect(cell.getByTestId('save-note')).toHaveText(
    'This ticket is in “Synthetic Power”, a hidden category, so its kind cannot change. Pick another category first, then change the kind. Nothing was saved.',
  );
});

test('History is the whole trail: changes and comments, newest first, with who and when', async ({ page }) => {
  await openShell(page, '/i/FT-25');
  const area = itemArea(page);
  await area.getByRole('tab', { name: 'History 4' }).click();
  const rows = area.getByTestId('history-row');
  await expect(rows).toHaveCount(4);
  await expect(rows.nth(0)).toContainText('Changed: status');
  await expect(rows.nth(0)).toContainText('Agent, claude');
  await expect(rows.nth(1)).toHaveAttribute('data-what', 'comment');
  await expect(rows.nth(1)).toContainText('Comment added');
  await expect(rows.nth(1)).toContainText('Read the synthetic packs again.');
  await expect(rows.nth(2)).toHaveAttribute('data-prov', 'flynn');
  await expect(rows.nth(2)).toContainText('Flynn');
  await expect(rows.nth(3)).toContainText('Created');
  // a comment added here joins the trail at the top
  await area.getByRole('textbox', { name: 'Add a comment' }).fill('Synthetic follow-up');
  await area.getByRole('button', { name: 'Comment', exact: true }).click();
  await expect(rows).toHaveCount(5);
  await expect(rows.nth(0)).toContainText('Synthetic follow-up');
});

// FT-673: the history says what each change did, old → new; tags are chips;
// a connected ticket shows its kind icon and its status.
test('History and Activity show old and new values', async ({ page }) => {
  await openShell(page, '/i/FT-27');
  const area = itemArea(page);
  // Activity: the comment and the status, priority, tags, description and kind changes (not the category)
  await expect(area.getByRole('tab', { name: 'Activity 5' })).toHaveAttribute('aria-selected', 'true');
  const lines = area.getByTestId('status-change');
  await expect(lines).toHaveCount(4);
  await expect(lines.nth(0)).toContainText('Status: Backlog → To do; Priority: — → High · claude');
  await expect(lines.nth(1)).toContainText('Tags: + ui-test, scratch · Flynn');
  await expect(lines.nth(2)).toContainText('Description edited · Flynn');
  await expect(lines.nth(3)).toContainText('Kind: Bug → Task · Flynn');
  // History: every change with its values, newest first
  await area.getByRole('tab', { name: 'History 7' }).click();
  const rows = area.getByTestId('history-row');
  await expect(rows).toHaveCount(7);
  await expect(rows.nth(0)).toContainText('Kind: Bug → Task');
  await expect(rows.nth(1)).toContainText('Description edited');
  await expect(rows.nth(2)).toContainText('Tags: + ui-test, scratch');
  await expect(rows.nth(3)).toContainText('Category: — → Synthetic Power');
  await expect(rows.nth(4).getByTestId('history-change')).toHaveText(['Status: Backlog → To do', 'Priority: — → High']);
  await expect(rows.nth(5)).toHaveAttribute('data-what', 'comment');
  await expect(rows.nth(6)).toContainText('Created');
  // the description's text is never in the history
  await expect(area.getByRole('tabpanel')).not.toContainText('Wire the');
});

test('tags are chips: ✕ removes one, Enter or a comma adds one, existing tags are suggested', async ({ page }) => {
  const state = await openShell(page, '/i/FT-27');
  const area = itemArea(page);
  const chips = area.locator('[data-field="tags"] .tag');
  await expect(chips).toHaveText(['ui-test', 'scratch']);
  // tags used on other items are offered, the ticket's own are not
  await expect(area.locator('datalist option[value="house"]')).toHaveCount(1);
  await expect(area.locator('datalist option[value="ui-test"]')).toHaveCount(0);
  await area.getByRole('button', { name: 'Remove tag scratch' }).click();
  await expect(chips).toHaveText(['ui-test']);
  expect(planned(state.commands).at(-1)!.set).toEqual({ tags: ['ui-test'] });
  expect(planned(state.commands).at(-1)!.expected_version).toBe('v:6');
  // Enter adds; the word is made a tag (lower case). Found by its label: with
  // suggestions (a datalist) the box's role is combobox, without them textbox
  const box = area.getByLabel('Add a tag', { exact: true });
  await box.fill('Wiring');
  await box.press('Enter');
  await expect(chips).toHaveText(['ui-test', 'wiring']);
  expect(planned(state.commands).at(-1)!.set).toEqual({ tags: ['ui-test', 'wiring'] });
  // a comma adds what is before it
  await box.pressSequentially('shed,');
  await expect(chips).toHaveText(['ui-test', 'wiring', 'shed']);
  await expect(box).toHaveValue('');
  // the keyboard reaches each ✕
  await area.getByRole('button', { name: 'Remove tag wiring' }).focus();
  await page.keyboard.press('Enter');
  await expect(chips).toHaveText(['ui-test', 'shed']);
});

test('the Links tab shows each ticket with its kind icon and status pill', async ({ page }) => {
  await openShell(page, '/i/FT-27');
  const area = itemArea(page);
  await area.getByRole('tab', { name: 'Links 5' }).click();
  const panel = area.getByRole('tabpanel');
  // four tickets carry a kind icon, named on hover; the outside link has none
  await expect(panel.getByTestId('link-kind')).toHaveCount(4);
  await expect(panel.locator('[data-rel="parent"]').getByRole('img', { name: 'Epic' })).toBeVisible();
  const links = panel.locator('[data-rel="link"]');
  await expect(links.nth(1).getByRole('img', { name: 'Bug' })).toBeVisible();
  await expect(links.nth(1).locator('svg title')).toHaveText('Bug');
  await expect(links.nth(2).getByTestId('link-kind')).toHaveCount(0);
  // the status as a word, coloured by its group
  const parent = panel.locator('[data-rel="parent"]').getByTestId('link-status');
  await expect(parent).toHaveText('Active');
  await expect(parent).toHaveAttribute('data-tone', 'active');
  const child = panel.locator('[data-rel="child"]').getByTestId('link-status');
  await expect(child).toHaveText('Done');
  await expect(child).toHaveAttribute('data-tone', 'done');
  await expect(links.nth(0).getByTestId('link-status')).toHaveText('Doing');
  await expect(links.nth(0).getByTestId('link-status')).toHaveAttribute('data-tone', 'active');
  await expect(links.nth(1).getByTestId('link-status')).toHaveText('Confirmed');
  await expect(links.nth(1).getByTestId('link-status')).toHaveAttribute('data-tone', 'todo');
  // each row is one line: relation, icon, id, title and status side by side; a long title ends in an ellipsis, whole in its hover
  const title = links.nth(0).locator('.lt');
  await expect(title).toHaveAttribute('title', 'Replace the synthetic porch light');
  expect(await title.evaluate((el) => getComputedStyle(el).whiteSpace)).toBe('nowrap');
  expect(await title.evaluate((el) => getComputedStyle(el).textOverflow)).toBe('ellipsis');
  const idBox = (await links.nth(0).getByRole('link', { name: 'FT-2' }).boundingBox())!;
  const titleBox = (await title.boundingBox())!;
  expect(Math.abs(idBox.y + idBox.height / 2 - (titleBox.y + titleBox.height / 2))).toBeLessThan(4);
});

test("an agent's long description gets one badge by its heading, not a dotted underline on every line", async ({ page }) => {
  await openShell(page, '/i/FT-25');
  const desc = page.getByTestId('description');
  await expect(desc.getByTestId('ai-badge')).toHaveText('AI · unconfirmed');
  await expect(desc.locator('[data-testid="ai-guess"], .guess')).toHaveCount(0);
  // a short value an agent wrote keeps its underline
  await expect(page.getByTestId('fields').locator('[data-field="status"] [data-testid="ai-guess"]')).toHaveText('Asked');
});

test('the unconfirmed badge under a field label never covers the value, at any pane width (FT-693)', async ({ page }) => {
  const long = 'Synthetic first words of a value that runs on for long enough to fill the line and wrap to the next one';
  const field = (name: string, type: string, prov: string | null) => ({ name, type, value: type === 'checklist' ? [{ text: long, done: false }, { text: 'second', done: true }] : long, prov });
  const fields = [
    { name: 'subject', type: 'text', value: 'Synthetic badge ticket', prov: 'flynn' },
    field('acceptance', 'checklist', 'agent'),
    field('steps', 'checklist', null),
    field('origin_note', 'markdown', 'agent'),
    field('recommendation', 'markdown', null),
    field('a_synthetic_unbrokenlongfieldname', 'markdown', 'agent'),
    field('notes', 'markdown', 'flynn'),
  ];
  const id = 'FT-77';
  const T = 1_760_000_000_000;
  const detail = { id, kind: 'task', v: 'v:1', title: 'Synthetic badge ticket', created: T, updated: T, closed: null, provenance: { by: 'desk-a', prov: 'agent' }, fields, parent: null, children: [], links: [], attachments: [], history: [], comments: [] };
  await openShell(page, `/i/${id}`, { items: [{ id, kind: 'task', title: 'Synthetic badge ticket', status: 'todo', tags: [], updated: T, v: 'v:1', seq: 1 }], detail: { [id]: detail } });
  const box = page.getByTestId('fields');
  const badges = box.locator('.k .badge');
  await expect(badges).toHaveCount(5);
  const check = async (where: string) => {
    const rows = await box.locator('.prop', { has: page.locator('.badge') }).evaluateAll((els) =>
      els.map((el) => {
        const r = (q: string) => el.querySelector(q)!.getBoundingClientRect();
        return { name: el.querySelector('.k')!.textContent, label: r('.k').right, badge: r('.badge').right, value: r('.v').left, width: r('.v').width, over: el.scrollWidth - el.clientWidth };
      }),
    );
    for (const r of rows) {
      const what = `${where}: ${r.name}`;
      expect(Math.round(r.badge), what).toBeLessThanOrEqual(Math.round(r.label));
      expect(Math.round(r.badge), what).toBeLessThanOrEqual(Math.round(r.value));
      expect(Math.round(r.width), what).toBeGreaterThanOrEqual(120);
      expect(r.over, what).toBeLessThanOrEqual(1);
    }
  };
  await check('as it opens');
  if ((page.viewportSize()?.width ?? 0) < 1100) return;
  // the line between the list and the ticket at both of its ends, also in the smallest split window
  const line = page.getByRole('separator', { name: 'Resize the ticket list' });
  for (const width of [1440, 1100]) {
    await page.setViewportSize({ width, height: 900 });
    for (const key of ['Home', 'End']) {
      // pressed again if the window's new size was not measured yet
      await expect(async () => {
        await line.press(key);
        expect(await line.getAttribute('aria-valuenow')).toBe(await line.getAttribute(key === 'Home' ? 'aria-valuemin' : 'aria-valuemax'));
        if (key === 'End') expect(Math.round((await page.locator('[data-ticket-pane]').boundingBox())!.width)).toBeLessThanOrEqual(425);
      }).toPass();
      await check(`${width} px, ${key}`);
    }
  }
});

test('an open ticket lights Tickets in the menu, another record lights nothing (FT-1677)', async ({ page }) => {
  await openShell(page, '/i/FT-1');
  const tickets = (await openMenu(page)).getByRole('link', { name: 'Tickets', exact: true });
  await expect(tickets).toHaveAttribute('aria-current', 'page');
  await page.goto('/i/CDX-1');
  await expect((await openMenu(page)).getByRole('link', { name: 'Tickets', exact: true })).not.toHaveAttribute('aria-current', 'page');
});

test('the long text of a loop record has its ids as links (FT-1677)', async ({ page }) => {
  const state = newState({ signedIn: true });
  state.detail['OL-9'] = {
    ...(state.detail['FT-2'] as object),
    id: 'OL-9',
    kind: 'open_loop',
    title: 'Synthetic loop',
    fields: [{ name: 'body', type: 'text', value: 'Check that FT-2 is finished before the next synthetic run starts.', prov: 'flynn' }],
  };
  await mockApi(page, state);
  await page.goto('/i/OL-9');
  await expect(page.locator('[data-field="body"]').getByRole('link', { name: 'FT-2' })).toHaveAttribute('href', '/i/FT-2');
});

// FT-1940: an update to a finished status is refused (rule TK-001), so the pick closes or reopens
test('a finished status closes the ticket, and an open one reopens it', async ({ page }) => {
  const state = await openShell(page, '/i/FT-1');
  const main = itemArea(page);
  await main.getByRole('button', { name: 'Edit Status' }).click();
  await main.getByRole('combobox', { name: 'Status' }).selectOption('done');
  await expect(main.getByTestId('close-confirm')).toHaveText('Close as Done?');
  await main.getByRole('button', { name: 'Close as Done' }).press('Enter');
  await expect(page.getByTestId('save-note')).toHaveText('Saved.');
  await expect(page.getByTestId('closed-chip')).toBeVisible();
  await main.getByRole('button', { name: 'Edit Status' }).click();
  await main.getByRole('combobox', { name: 'Status' }).selectOption('doing');
  await expect(page.getByTestId('closed-chip')).toHaveCount(0);
  expect(planned(state.commands)).toEqual([
    { op: 'close', id: 'FT-1', expected_version: 'v:2', status: 'done' },
    { op: 'reopen', id: 'FT-1', expected_version: 'v:3', status: 'doing' },
  ]);
});

test('arrow keys and a typed letter in the Status list close nothing', async ({ page }) => {
  const registry = newRegistry();
  const status = registry.kinds.find((k) => k.name === 'task')!.fields.find((f) => f.name === 'status')!;
  status.options = ['open', 'done', 'canceled'];
  const state = await openShell(page, '/i/FT-1', { registry });
  const main = itemArea(page);
  await main.getByRole('button', { name: 'Edit Status' }).click();
  const pick = main.getByRole('combobox', { name: 'Status' });
  await pick.press('ArrowDown');
  await pick.press('Enter');
  await pick.press('c');
  await pick.press('Enter');
  await pick.press('Escape');
  await expect(page.getByTestId('closed-chip')).toHaveCount(0);
  expect(state.commands).toEqual([]);
});

test('done to canceled reopens and closes again in one plan, after the confirm', async ({ page }) => {
  const registry = newRegistry();
  const status = registry.kinds.find((k) => k.name === 'task')!.fields.find((f) => f.name === 'status')!;
  status.options = ['open', 'done', 'canceled'];
  const state = await openShell(page, '/i/FT-1', { registry });
  const main = itemArea(page);
  await main.getByRole('button', { name: 'Edit Status' }).click();
  await main.getByRole('combobox', { name: 'Status' }).selectOption('done');
  await main.getByRole('button', { name: 'Close as Done' }).click();
  await expect(page.getByTestId('closed-chip')).toBeVisible();
  await main.getByRole('button', { name: 'Edit Status' }).click();
  await main.getByRole('combobox', { name: 'Status' }).selectOption('canceled');
  await expect(main.getByTestId('close-confirm')).toHaveText('Change to Canceled?');
  await main.getByRole('button', { name: 'Change to Canceled' }).click();
  await expect(main.locator('[data-field="status"]')).toHaveText('Canceled');
  const plans = state.commands.filter((c) => c.mode === 'plan');
  expect(plans.at(-1)!.ops).toEqual([
    { op: 'reopen', id: 'FT-1', expected_version: 'v:3' },
    { op: 'close', status: 'canceled', id: 'FT-1', expected_version: 'v:3' },
  ]);
});

test('ids in a comment are links, lines stay lines, and Cmd+Enter sends (FT-2010)', async ({ page }) => {
  const state = await openShell(page, '/i/FT-1');
  const area = itemArea(page);
  const box = area.getByPlaceholder('Add a comment…');
  await box.fill('**Synthetic** first line about CDX-1\nsecond line about RL-16');
  await box.press('ControlOrMeta+Enter');
  const added = area.getByTestId('comment').last();
  await expect(added.getByRole('link', { name: 'CDX-1' })).toHaveAttribute('href', '/i/CDX-1');
  await expect(added.getByRole('link', { name: 'RL-16' })).toHaveAttribute('href', '/i/RL-16');
  await expect(added.locator('strong')).toHaveText('Synthetic');
  await expect(added).toContainText('first line about CDX-1\nsecond line', { useInnerText: true });
  expect(state.commands.filter((c) => c.mode === 'apply').map((c) => c.ops)).toEqual([
    [{ op: 'comment', id: 'FT-1', body: '**Synthetic** first line about CDX-1\nsecond line about RL-16' }],
  ]);
});

test('a hostile and very long comment stays words (FT-2010)', async ({ page }) => {
  const state = await openShell(page, '/i/FT-1');
  const area = itemArea(page);
  const body = [
    '<script>window.__pwned = 1</script>',
    '<img src=x onerror="window.__pwned = 2">',
    '[a](javascript:window.__pwned=3)',
    '![i](https://t.test/img.png)',
    'x'.repeat(50_000),
    'the last line',
  ].join('\n');
  const box = area.getByPlaceholder('Add a comment…');
  await box.fill(body);
  await box.press('ControlOrMeta+Enter');
  const added = area.getByTestId('comment').last();
  await expect(added).toContainText('the last line');
  await expect(added).toContainText('<script>window.__pwned = 1</script>');
  await expect(added.locator('img, script, iframe')).toHaveCount(0);
  const hrefs = await added.locator('a').evaluateAll((as) => as.map((a) => a.getAttribute('href') ?? ''));
  expect(hrefs.filter((h) => !/^(https?:\/\/|\/)/.test(h))).toEqual([]);
  expect(await page.evaluate(() => (window as unknown as { __pwned?: number }).__pwned)).toBeUndefined();
  expect(state.commands.filter((c) => c.mode === 'apply').map((c) => c.ops)).toEqual([[{ op: 'comment', id: 'FT-1', body }]]);
});

test('regression_2010_up_watch_says_what_it_is: an item the up/down watch added says so', async ({ page }) => {
  const state = newState({ signedIn: true });
  (state.detail['FT-1'] as { provenance: unknown }).provenance = { by: 'up', prov: 'outside' };
  await mockApi(page, state);
  await page.goto('/i/FT-1');
  await expect(page.getByTestId('item-prov')).toHaveText('Added by the up/down watch');
});
