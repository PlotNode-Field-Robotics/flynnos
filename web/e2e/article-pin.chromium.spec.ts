import { expect, test } from './fixtures';
import { LINK, addVirtualAuthenticator, mockApi, newState } from './mockapi';

// Pinning a Codex article (FT-1557): the sheet says what is being pinned, and
// the write takes a passkey check (the owner step-up).

// a passkey needs a host name; the default address is an IP
test.use({ baseURL: 'http://localhost:4173' });

const T0 = Date.UTC(2026, 11, 1, 12, 0, 0);

function article() {
  return {
    id: 'CDX-1', kind: 'article', v: 'v:3', title: 'Synthetic standing note', created: T0, updated: T0, closed: null,
    provenance: { by: 'desk-a', prov: 'agent' }, fields: [], parent: null, children: [], links: [], history: [],
    article: {
      type: 'note', area: null, why: null, body: 'Synthetic text.', notes: null, tags: [], need: [], applies: {}, claims: [],
      pinned: false, favorite: false, label: null, files: [], current: 3,
      versions: [{ v: 3, t: T0, by: 'desk-a', prov: 'agent', what: 'changed', fields: ['body'] }],
      review: { state: 'unchecked', v: 3 },
    },
  };
}

async function start(page: import('@playwright/test').Page) {
  const state = newState({ detail: { 'CDX-1': article() } });
  await mockApi(page, state);
  await addVirtualAuthenticator(page);
  await page.goto(`/enrol#${LINK}`);
  await page.getByLabel('Name this device').fill('Synthetic test phone');
  await page.getByRole('button', { name: 'Make the passkey' }).click();
  await expect(page.getByRole('heading', { name: 'Home' })).toBeVisible();
  await page.goto('/i/CDX-1');
  return state;
}

test('pin and unpin with the passkey, after seeing what is pinned', async ({ page }) => {
  const state = await start(page);
  await page.getByTestId('pin-open').click();
  const sheet = page.getByTestId('pin-confirm');
  await expect(sheet).toContainText('Synthetic standing note');
  await expect(sheet).toContainText('Version 3');
  await expect(sheet).toContainText('last changed by desk-a');
  await page.getByTestId('pin-passkey').click();
  await expect(page.getByTestId('pin-note')).toContainText('Pinned');
  await expect(page.getByTestId('pin-open')).toHaveText('Unpin');
  await page.getByTestId('pin-open').click();
  await page.getByTestId('pin-passkey').click();
  await expect(page.getByTestId('pin-open')).toHaveText('Pin');
  expect(state.ownerApplied).toEqual([
    { op: 'update', id: 'CDX-1', expected_version: 'v:3', set: { pinned: true } },
    { op: 'update', id: 'CDX-1', expected_version: 'v:4', set: { pinned: false } },
  ]);
});

test('a text changed meanwhile is not pinned and the page reloads', async ({ page }) => {
  const state = await start(page);
  await page.getByTestId('pin-open').click();
  const d = state.detail['CDX-1'] as ReturnType<typeof article>;
  d.v = 'v:4';
  d.title = 'Synthetic note, rewritten';
  await page.getByTestId('pin-passkey').click();
  await expect(page.getByTestId('pin-note')).toContainText('changed since you opened it');
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Synthetic note, rewritten');
  expect(state.ownerApplied).toEqual([]);
});

test('the article is not pinned when it cannot be read again to check it', async ({ page }) => {
  const state = await start(page);
  await page.getByTestId('pin-open').click();
  // the one read between the plan and the passkey check fails
  await page.route('**/api/v1/items/CDX-1', (route) => route.fulfill({ status: 500, json: { error: 'internal' } }), { times: 1 });
  await page.getByTestId('pin-passkey').click();
  await expect(page.getByTestId('pin-note')).toContainText('could not be read again');
  await expect(page.getByTestId('pin-note')).toContainText('Nothing was pinned');
  expect(state.ownerApplied).toEqual([]);
});

test('a pinned article changed since by an agent says so, on its page and in the Codex', async ({ page }) => {
  const state = await start(page);
  const d = state.detail['CDX-1'] as { article: Record<string, unknown> };
  d.article.pinned = true;
  d.article.changed_since_pin = 'desk-a';
  state.items.push({ id: 'CDX-1', v: 'v:3', kind: 'article', title: 'Synthetic standing note', tags: [], updated: T0, seq: 1 });
  await page.goto('/i/CDX-1');
  await expect(page.getByTestId('changed-since-pin')).toHaveText('changed since you pinned it, by desk-a');
  await page.goto('/codex');
  await expect(page.getByTestId('codex-changed-since-pin')).toHaveText('changed since you pinned it, by desk-a');
});
