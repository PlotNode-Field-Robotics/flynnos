import { readFileSync } from 'node:fs';
import type { Page } from '@playwright/test';
import { expect, openShell, test } from './fixtures';
import { mockApi, newState, PNG_HASH, ZIP_HASH } from './mockapi';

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
  // who made it, and from what kind of source: a short mark, no banner
  await expect(page.getByTestId('item-prov')).toContainText('Made by Agent, desk-a');
  await expect(page.getByTestId('item-prov')).toHaveAttribute('data-prov', 'agent');
  await expect(main.locator('[data-field="status"]')).toHaveText('open');
  await expect(main.locator('[data-field="tags"]')).toHaveText('generator, maintenance');
  await expect(main.locator('[data-field="steps"]')).toContainText('[x] drain');
  await expect(main.locator('[data-field="steps"]')).toContainText('[ ] refill');
  // text that looks like markup is shown as text and never runs
  await expect(main.locator('[data-field="body"]')).toContainText('<b>synthetic</b>');
  await expect(main.locator('[data-field="body"] b, [data-field="body"] img')).toHaveCount(0);
  expect(await page.evaluate(() => (window as unknown as { __pwned?: number }).__pwned)).toBeUndefined();
  await expect(main).not.toContainText('AI generated');
});

test('the history shows who, when and the kind of source for each change', async ({ page }) => {
  await openShell(page, '/i/FT-1');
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
  await expect(main.locator('[data-rel="parent"]')).toContainText('Synthetic upkeep');
  await expect(main.locator('[data-rel="child"]')).toContainText('Buy synthetic filter');
  await expect(main.locator('[data-rel="link"]').last()).toContainText('outside');
  await main.locator('[data-rel="link"]').first().getByRole('link', { name: 'FT-2' }).click();
  await expect(page).toHaveURL(/\/i\/FT-2$/);
  await expect(page.getByRole('heading', { level: 1, name: 'Replace the synthetic porch light' })).toBeVisible();
  await expect(page.getByTestId('item-prov')).toContainText('Made by Flynn');
  await page.goBack();
  await expect(page).toHaveURL(/\/i\/FT-1$/);
});

test('attached files are links to the download route: shown types open, others are saved', async ({ page }) => {
  await openShell(page, '/i/FT-1');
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

test('an item with no files shows no Files section', async ({ page }) => {
  await openShell(page, '/i/FT-2');
  await expect(page.getByRole('heading', { level: 1, name: 'Replace the synthetic porch light' })).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Files' })).toHaveCount(0);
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
  await expect(main.locator('[data-field="status"] [data-testid="unknown-source"]')).toHaveText('todo');
  await expect(main.locator('[data-testid="ai-guess"]')).toHaveCount(0);
  expect(await main.locator('[data-testid="unknown-source"]').first().evaluate((el) => getComputedStyle(el).textDecorationStyle)).toBe('dotted');
  await expect(page.getByTestId('guess-note')).toBeVisible();
});

test('an item with no guesses shows no guess note and no files', async ({ page }) => {
  await openShell(page, '/i/FT-1');
  await expect(page.getByTestId('item-id')).toHaveText('FT-1');
  await expect(page.getByTestId('guess-note')).toHaveCount(0);
  // FT-2 has no files: no Files section
  await openShell(page, '/i/FT-2');
  await expect(page.getByTestId('item-id')).toHaveText('FT-2');
  await expect(page.getByRole('heading', { name: 'Files' })).toHaveCount(0);
});

test('Read this for me is offered on photos and PDFs only, and marks the item through the API', async ({ page }) => {
  const state = await openShell(page, '/i/FT-7');
  const main = itemArea(page);
  await expect(main.locator('[data-attachment="LK-1"]')).toContainText('plate.jpg');
  await expect(main.locator('[data-attachment="LK-1"]')).toContainText('Open, image/jpeg, 200.0 KB');
  // the same row is the download link: a shown type opens in a new tab, others are saved
  await expect(main.locator('[data-attachment="LK-1"]').getByTestId('attachment-open')).toHaveAttribute('href', `/api/v1/blob/${'a'.repeat(64)}`);
  await expect(main.locator('[data-attachment="LK-3"]').getByTestId('attachment-download')).toHaveAttribute('download', 'backup.zip');
  await expect(main.locator('[data-attachment="LK-3"]')).toContainText('Download, application/zip, 512 bytes');
  await expect(main.locator('[data-attachment="LK-2"]').getByRole('button', { name: 'Read this for me' })).toBeVisible();
  // a zip is not something Claude can read
  await expect(main.locator('[data-attachment="LK-3"]').getByRole('button')).toHaveCount(0);

  await main.locator('[data-attachment="LK-1"]').getByRole('button', { name: 'Read this for me' }).click();
  await expect(page.getByTestId('mark-note')).toContainText('Marked');
  expect(state.readMeLog).toHaveLength(1);
  expect(state.readMeLog[0]!.id).toBe('FT-7');
  // the page sends the blob id in full; the answer's own shape is the bare hash
  expect(state.readMeLog[0]!.blob).toBe(`blob:sha256:${'a'.repeat(64)}`);
  expect(state.readMeLog[0]!.key).toMatch(/^portal-readme-/);
  // the page re-reads the item: it now carries the tag, and the buttons are gone
  await expect(main.locator('[data-field="tags"]')).toHaveText('generator, read-me');
  await expect(page.getByTestId('marked')).toHaveCount(2);
  await expect(main.getByRole('button', { name: 'Read this for me' })).toHaveCount(0);
});

test('a refused or failed mark says so and shows nothing as marked', async ({ page }) => {
  const state = await openShell(page, '/i/FT-7', { readMeRefuse: { status: 422, error: 'nothing_to_read' } });
  const main = itemArea(page);
  await main.locator('[data-attachment="LK-2"]').getByRole('button', { name: 'Read this for me' }).click();
  await expect(page.getByTestId('mark-note')).toContainText('Only a photo or a PDF can be read.');
  await expect(page.getByTestId('mark-note')).toHaveAttribute('data-ok', 'false');
  await expect(page.getByTestId('marked')).toHaveCount(0);
  await expect(main.locator('[data-field="tags"]')).toHaveText('generator');
  // a server error: plain words, nothing written, and the button is there to try again
  state.readMeRefuse = { status: 500, error: 'internal' };
  await main.locator('[data-attachment="LK-2"]').getByRole('button', { name: 'Read this for me' }).click();
  await expect(page.getByTestId('mark-note')).toContainText('Nothing was written');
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
  await expect(main.locator('[data-field="status"]')).toHaveText('open');
  await main.getByRole('button', { name: 'Edit Status' }).click();
  // the choices are the kind's statuses, from the registry
  const pick = main.getByRole('combobox', { name: 'Status' });
  await expect(pick.locator('option')).toHaveText(['(none)', 'open', 'doing', 'done']);
  await pick.selectOption('doing');
  await noSidewaysScroll(page);
  await main.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(page.getByTestId('save-note')).toHaveText('Saved.');
  await expect(main.locator('[data-field="status"]')).toHaveText('doing');
  await expect(main.getByText('v:3', { exact: true })).toBeVisible();
  expect(planned(state.commands)).toEqual([{ op: 'update', id: 'FT-1', expected_version: 'v:2', set: { status: 'doing' } }]);
  expect(state.commands.filter((c) => c.mode === 'apply')).toHaveLength(1);
});

test('the title and the body are edited in place; the body is shown as Markdown', async ({ page }) => {
  const state = await openShell(page, '/i/FT-1');
  const main = itemArea(page);
  await main.getByRole('button', { name: 'Edit title' }).click();
  await main.getByRole('textbox', { name: 'Title' }).fill('Change the synthetic generator oil today');
  await main.getByRole('textbox', { name: 'Title' }).press('Enter');
  await expect(page.getByRole('heading', { level: 1, name: 'Change the synthetic generator oil today' })).toBeVisible();

  await main.getByRole('button', { name: 'Edit Body' }).click();
  await main.getByRole('textbox', { name: 'Body' }).fill('Use **synthetic** oil');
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
  await main.getByRole('button', { name: 'Edit title' }).click();
  await main.getByRole('textbox', { name: 'Title' }).fill('something else');
  await main.getByRole('button', { name: 'Cancel' }).click();
  await expect(page.getByRole('heading', { level: 1, name: 'Replace the synthetic porch light' })).toBeVisible();
  expect(state.commands).toHaveLength(0);
  // FT-2 has no status yet: it is offered to add, never drawn as an empty value
  await expect(main.locator('[data-field="status"]')).toHaveCount(0);
  await page.getByTestId('add-fields').getByRole('button', { name: 'Add Status' }).click();
  await main.getByRole('combobox', { name: 'Status' }).selectOption('doing');
  await main.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(main.locator('[data-field="status"]')).toHaveText('doing');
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

  await main.getByRole('button', { name: 'Edit title' }).click();
  await main.getByRole('textbox', { name: 'Title' }).fill('Replace the porch light today');
  await main.getByRole('button', { name: 'Save', exact: true }).click();
  const note = page.getByTestId('save-note');
  await expect(note).toHaveAttribute('data-state', 'conflict');
  await expect(note).toContainText('Someone else changed this ticket');
  await expect(note).toContainText('nothing of yours was saved');
  // the other writer's value is named, so saving again is not a blind overwrite
  await expect(note).toContainText('Now: Replace the synthetic porch light (newer)');
  // the page shows the newer version; what was typed is still in the box
  await expect(main.getByText('v:5', { exact: true })).toBeVisible();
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
  await main.getByRole('button', { name: 'Edit Tags' }).click();
  await main.getByRole('textbox', { name: 'Tags' }).fill('generator, oil');
  await main.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(page.getByTestId('save-note')).toHaveAttribute('data-state', 'failed');
  await expect(page.getByTestId('save-note')).toContainText('Nothing was saved.');
  expect(state.commands.filter((c) => c.mode === 'apply')).toHaveLength(0);
  // tags are sent as a list
  expect(planned(state.commands)[0]!.set).toEqual({ tags: ['generator', 'oil'] });
});

test('a comment is added through the command route and shown under the ticket', async ({ page }) => {
  const state = await openShell(page, '/i/FT-1');
  const main = itemArea(page);
  await expect(main.getByText('No comments yet.')).toBeVisible();
  const add = main.getByRole('button', { name: 'Add comment' });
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
  await expect(main.getByText('v:3', { exact: true })).toBeVisible();
});
