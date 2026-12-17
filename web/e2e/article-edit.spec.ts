import { expect, openShell, test } from './fixtures';
import type { MockState } from './mockapi';

// Codex C9 (FT-1036): the edit view of an article. The API is the mock
// (synthetic data); the real write path is the command route, and which
// fields may be written back (`exact`) is tested in Rust (portal_item.rs).

const T0 = Date.UTC(2026, 11, 1, 12, 0, 0);

const article = (over: Record<string, unknown> = {}) => ({
  id: 'CDX-1',
  kind: 'article',
  v: 'v:3',
  title: 'Synthetic meter notes',
  created: T0,
  updated: T0,
  closed: null,
  provenance: { by: 'desk-a', prov: 'agent' },
  fields: [],
  parent: null,
  children: [],
  links: [],
  history: [],
  article: {
    type: 'manual',
    area: 'bench.synthetic',
    why: 'Kept for the bench',
    body: '# Wiring\n\nConnect the lead.',
    notes: null,
    tags: [],
    need: [],
    applies: {},
    claims: [
      { id: 'c1', text: 'Input is 50 V max', mark: 'source-says', applies: { model: 'SYN-1' }, source: 'manual p. 3', at: null },
      { id: 'c2', text: 'Fan runs at idle', mark: 'flynn-saw', applies: {}, source: null, at: null },
    ],
    pinned: false,
    favorite: false,
    label: null,
    files: [],
    current: 3,
    versions: [],
    exact: ['title', 'why', 'body', 'notes', 'claims'],
    ...over,
  },
});

const open = (detail: unknown, over: Partial<MockState> = {}) => (page: Parameters<typeof openShell>[0]) =>
  openShell(page, '/i/CDX-1', { detail: { 'CDX-1': structuredClone(detail) }, ...over });

/** The update op the last plan sent. */
const lastOp = (state: MockState) => {
  const plans = state.commands.filter((c) => c.mode === 'plan');
  return ((plans.at(-1)?.ops ?? []) as Record<string, unknown>[])[0]!;
};

test('the reader shows claim ids and an Edit button; the editor previews the text as it is typed', async ({ page }) => {
  await open(article())(page);
  await expect(page.getByTestId('claim-id')).toHaveText(['c1', 'c2']);
  await page.getByTestId('article-edit-open').click();
  const edit = page.getByTestId('article-edit');
  await expect(edit.getByRole('heading', { level: 1 })).toContainText('Editing CDX-1');
  await expect(page.getByTestId('edit-title')).toHaveValue('Synthetic meter notes');
  await expect(page.getByTestId('edit-preview').getByRole('heading', { name: 'Wiring' })).toBeVisible();
  await page.getByTestId('edit-body').fill('# Safety\n\nNever **above** 50 V.');
  await expect(page.getByTestId('edit-preview').getByRole('heading', { name: 'Safety' })).toBeVisible();
  await expect(page.getByTestId('edit-preview').locator('strong')).toHaveText('above');
  // markup typed into the text stays text in the preview
  await page.getByTestId('edit-body').fill('<img src=x onerror="window.__pwned=1">');
  await expect(page.getByTestId('edit-preview')).toContainText('<img src=x');
  await expect(page.getByTestId('edit-preview').locator('img')).toHaveCount(0);
  expect(await page.evaluate(() => (window as unknown as { __pwned?: number }).__pwned)).toBeUndefined();
});

test('a save sends one update of only the changed fields, pinned to the version it started from', async ({ page }) => {
  const state = await open(article())(page);
  await page.getByTestId('article-edit-open').click();
  await page.getByTestId('edit-title').fill('Synthetic meter notes, second print');
  const claims = page.getByTestId('edit-claim');
  await expect(claims).toHaveCount(2);
  await claims.nth(0).getByTestId('edit-claim-mark').selectOption('tested');
  await page.getByTestId('edit-add-claim').click();
  await expect(claims.nth(2)).toHaveAttribute('data-id', 'new');
  // an empty claim cannot be saved
  await expect(page.getByTestId('edit-save')).toBeDisabled();
  await claims.nth(2).getByTestId('edit-claim-text').fill('Fuse is 10 A');
  await claims.nth(2).getByTestId('edit-claim-source').fill('label on the back');
  await page.getByTestId('edit-save').click();

  await expect(page.getByTestId('article-saved')).toHaveText('Saved: version 4.');
  const op = lastOp(state);
  expect(op.expected_version).toBe('v:3');
  const set = op.set as Record<string, unknown>;
  expect(Object.keys(set).sort()).toEqual(['claims', 'title']);
  expect(set.title).toBe('Synthetic meter notes, second print');
  // ids are kept; the new claim has none until the server numbers it
  expect(set.claims).toEqual([
    { id: 'c1', text: 'Input is 50 V max', mark: 'tested', applies: { model: 'SYN-1' }, source: 'manual p. 3' },
    { id: 'c2', text: 'Fan runs at idle', mark: 'flynn-saw' },
    { text: 'Fuse is 10 A', mark: 'source-says', source: 'label on the back' },
  ]);
  // back in the reader with the new version
  await expect(page.getByTestId('claim-id')).toHaveText(['c1', 'c2', 'c3']);
  await expect(page.getByRole('heading', { level: 1, name: 'Synthetic meter notes, second print' })).toBeVisible();
});

test('a newer version saved meanwhile: their fields come in, a field both changed is settled side by side', async ({ page }) => {
  const state = await open(article())(page);
  await page.getByTestId('article-edit-open').click();
  await page.getByTestId('edit-body').fill('# Wiring\n\nMy version of the text.');
  await page.getByTestId('edit-claim').nth(1).getByTestId('edit-claim-mark').selectOption('tested');
  // someone else saves version 4 while the editor is open: new text and a new why
  const d = state.detail['CDX-1'] as ReturnType<typeof article>;
  d.v = 'v:4';
  d.provenance = { by: 'desk-a', prov: 'agent' };
  d.article.current = 4;
  d.article.body = '# Wiring\n\nTheir version of the text.';
  d.article.why = 'Kept for the bench and the van';

  await page.getByTestId('edit-save').click();
  const cf = page.getByTestId('edit-conflicts');
  await expect(cf).toBeVisible();
  await expect(page.getByTestId('conflict')).toHaveCount(1);
  await expect(page.getByTestId('conflict')).toHaveAttribute('data-field', 'body');
  await expect(cf).toContainText('My version of the text.');
  await expect(cf).toContainText('Their version of the text.');
  // nothing was written, and Save waits for the choice
  expect(state.commands.filter((c) => c.mode === 'apply')).toHaveLength(0);
  await expect(page.getByTestId('edit-save')).toBeDisabled();
  // the why only they changed came in without asking
  await expect(page.getByTestId('edit-why')).toHaveValue('Kept for the bench and the van');

  await page.getByTestId('conflict').getByRole('button', { name: 'Take theirs' }).click();
  await expect(cf).toHaveCount(0);
  await expect(page.getByTestId('edit-body')).toHaveValue('# Wiring\n\nTheir version of the text.');
  await page.getByTestId('edit-save').click();
  await expect(page.getByTestId('article-saved')).toHaveText('Saved: version 5.');
  const op = lastOp(state);
  expect(op.expected_version).toBe('v:4');
  // only my own change is sent: the claim mark
  expect(Object.keys(op.set as object)).toEqual(['claims']);
});

test('a field the page cannot show as stored is read only, and Flynn words articles have no editor', async ({ page }) => {
  await open(article({ exact: ['title', 'why', 'notes'] }))(page);
  await page.getByTestId('article-edit-open').click();
  await expect(page.getByTestId('edit-body')).toHaveCount(0);
  await expect(page.locator('[data-testid="locked"][data-field="body"]')).toBeVisible();
  await expect(page.locator('[data-testid="locked"][data-field="claims"]')).toBeVisible();
  await expect(page.getByTestId('edit-add-claim')).toHaveCount(0);

  await open(article({ type: 'words' }))(page);
  await expect(page.getByRole('heading', { level: 1, name: 'Synthetic meter notes' })).toBeVisible();
  await expect(page.getByTestId('article-edit-open')).toHaveCount(0);
  // an older server says nothing about it: nothing is offered
  await open(article({ exact: undefined }))(page);
  await expect(page.getByRole('heading', { level: 1, name: 'Synthetic meter notes' })).toBeVisible();
  await expect(page.getByTestId('article-edit-open')).toHaveCount(0);
});

test('cancel with changes asks a second press; nothing is sent', async ({ page }) => {
  const state = await open(article())(page);
  await page.getByTestId('article-edit-open').click();
  await page.getByTestId('edit-why').fill('Something else');
  await page.getByTestId('edit-cancel').click();
  await expect(page.getByTestId('edit-cancel')).toHaveText('Press again to throw away your changes');
  await page.getByTestId('edit-cancel').click();
  await expect(page.getByTestId('article-edit')).toHaveCount(0);
  await expect(page.getByTestId('article-why')).toContainText('Kept for the bench');
  expect(state.commands).toHaveLength(0);
});

test('a field the newer version holds as not shown in full is never saved, and a change to it is said lost', async ({ page }) => {
  const state = await open(article())(page);
  await page.getByTestId('article-edit-open').click();
  await page.getByTestId('edit-body').fill('# Wiring\n\nMine.');
  await page.getByTestId('edit-title').fill('A new title');
  // version 4 put a hidden record into the text: the page shows it scrubbed and not exact
  const d = state.detail['CDX-1'] as ReturnType<typeof article>;
  d.v = 'v:4';
  d.article.current = 4;
  d.article.body = '# Wiring\n\nAsk [hidden].';
  d.article.exact = ['title', 'why', 'notes', 'claims'];
  await page.getByTestId('edit-save').click();
  await expect(page.getByTestId('edit-failed')).toContainText('Your change to text could not be kept');
  await expect(page.getByTestId('edit-conflicts')).toHaveCount(0);
  await expect(page.locator('[data-testid="locked"][data-field="body"]')).toBeVisible();
  // the title is still mine, and saving now sends it alone, pinned to version 4
  await page.getByTestId('edit-save').click();
  await expect(page.getByTestId('article-saved')).toHaveText('Saved: version 5.');
  const op = lastOp(state);
  expect(op.expected_version).toBe('v:4');
  expect(op.set).toEqual({ title: 'A new title' });
});
