import { expect, openShell, test } from './fixtures';
import type { Page } from '@playwright/test';

// Portal stage 4: Find. The palette answers from the index kept on this
// device (IndexedDB), shows answer cards, and offers to capture what was
// typed. The server is the mock in mockapi.ts; every row is synthetic.

// the Commands button is hidden (FT-541 audit); the palette opens with its shortcut
async function openFind(page: Page) {
  await page.keyboard.press('ControlOrMeta+k');
  const dlg = page.getByRole('dialog', { name: 'Commands' });
  await expect(dlg).toBeVisible();
  return { dlg, box: dlg.getByRole('searchbox', { name: 'Find or capture' }) };
}

/** What IndexedDB holds now, or null if the app has not made the database yet. */
async function idb(page: Page): Promise<{ rows: number; marker: number } | null> {
  return page.evaluate(async () => {
    const dbs = await indexedDB.databases();
    if (!dbs.some((d) => d.name === 'flynn-index')) return null;
    return new Promise<{ rows: number; marker: number } | null>((resolve) => {
      const open = indexedDB.open('flynn-index');
      open.onsuccess = () => {
        const db = open.result;
        if (!db.objectStoreNames.contains('rows')) {
          db.close();
          return resolve(null);
        }
        const tx = db.transaction(['rows', 'meta'], 'readonly');
        const r = tx.objectStore('rows').count();
        const m = tx.objectStore('meta').count();
        tx.oncomplete = () => {
          db.close();
          resolve({ rows: r.result, marker: m.result });
        };
      };
      open.onerror = () => resolve(null);
    });
  });
}

test('a typed query answers from the local index with a card', async ({ page }) => {
  await openShell(page, '/');
  const { dlg, box } = await openFind(page);
  await box.fill('generator oil');
  const card = dlg.locator('[data-find-card]');
  await expect(card).toHaveAttribute('data-find-card', 'FT-1');
  await expect(card).toContainText('Change the synthetic generator oil');
  await expect(card).toContainText('open');
  await expect(card).toContainText('Updated');
  // the copy is on this device
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          new Promise<number>((resolve) => {
            const open = indexedDB.open('flynn-index');
            open.onsuccess = () => {
              const req = open.result.transaction('rows').objectStore('rows').count();
              req.onsuccess = () => resolve(req.result);
            };
          }),
      ),
    )
    .toBe(3);
});

test('prefixes narrow the search: t: tickets, n: notes, > commands', async ({ page }) => {
  await openShell(page, '/');
  const { dlg, box } = await openFind(page);
  await box.fill('t: generator');
  await expect(dlg.locator('[data-find-card]')).toHaveAttribute('data-find-card', 'FT-1');
  await expect(dlg.locator('[data-find-item]')).toHaveCount(0);
  await box.fill('n: generator');
  await expect(dlg.locator('[data-find-card]')).toHaveAttribute('data-find-card', 'CDX-1');
  await box.fill('> search');
  await expect(dlg.locator('[data-find-card]')).toHaveCount(0);
  await expect(dlg.getByRole('button', { name: /Go to Search/ })).toBeVisible();
  // no capture offer for a command search
  await expect(dlg.locator('[data-find-capture]')).toHaveCount(0);
});

test('a result row opens its item, and arrow keys move between rows', async ({ page }) => {
  await openShell(page, '/');
  const { dlg, box } = await openFind(page);
  await box.fill('generator');
  const card = dlg.locator('[data-find-card]');
  await expect(card).toHaveCount(1);
  await expect(dlg.locator('[data-find-item]')).toHaveCount(1);
  const first = await card.getAttribute('data-find-card');
  await box.press('ArrowDown');
  await expect(dlg.locator('[data-find-item]')).toBeFocused();
  const other = await dlg.locator('[data-find-item]').getAttribute('data-find-item');
  expect(other).not.toBe(first);
  await dlg.locator('[data-find-item]').click();
  await expect(page).toHaveURL(new RegExp(`/i/${other}$`));
  await expect(dlg).toBeHidden();
});

test('capture this: one press files it with no kind', async ({ page }) => {
  const state = await openShell(page, '/');
  const { dlg, box } = await openFind(page);
  await box.fill('buy a synthetic fuse');
  await dlg.getByRole('button', { name: 'Capture it' }).click();
  await expect(dlg.getByRole('status').filter({ hasText: 'Captured as FT-900' })).toBeVisible();
  expect(state.captured.size).toBe(1);
  const sent = state.bodies.filter((b) => b.includes('buy a synthetic fuse'));
  expect(sent).toHaveLength(1);
  const body = JSON.parse(sent[0]!) as Record<string, unknown>;
  // one field: no kind, no parent
  expect(Object.keys(body).sort()).toEqual(['idempotency_key', 'subject']);
});

test('capture that cannot reach the server says nothing was sent, then a retry works', async ({ page }) => {
  const state = await openShell(page, '/');
  const { dlg, box } = await openFind(page);
  await box.fill('porch');
  await expect(dlg.locator('[data-find-card]')).toHaveAttribute('data-find-card', 'FT-2');
  // the network fails for capture only (a later route wins over the mock)
  await page.route('**/api/v1/capture', (r) => r.abort('internetdisconnected'));
  await dlg.getByRole('button', { name: 'Capture it' }).click();
  await expect(dlg.getByRole('alert')).toContainText('may not have been sent');
  expect(state.captured.size).toBe(0);
  // the card still answers from the copy
  await expect(dlg.locator('[data-find-card]')).toHaveAttribute('data-find-card', 'FT-2');
  await page.unroute('**/api/v1/capture');
  await dlg.getByRole('button', { name: 'Try again' }).click();
  await expect(dlg.getByRole('status').filter({ hasText: 'Captured' })).toBeVisible();
  expect(state.captured.size).toBe(1);
});

test('the copy follows the server: a delta adds, a new epoch resets, people never show', async ({ page }) => {
  const state = await openShell(page, '/');
  const { dlg, box } = await openFind(page);
  await box.fill('lamp');
  await expect(dlg.locator('[data-find-card]')).toHaveCount(0);
  // the first listing has landed before the marker is used
  await expect(dlg.getByRole('status').filter({ hasText: '3 items' })).toBeVisible();

  // a change after the marker arrives as a delta
  state.head = 11;
  state.items.push({ id: 'FT-3', kind: 'task', title: 'Fix the synthetic lamp', status: 'open', tags: [], updated: 1_760_000_000_000, v: 'v:1', seq: 11 });
  await page.evaluate(() => dispatchEvent(new Event('online')));
  await expect(dlg.locator('[data-find-card]')).toHaveAttribute('data-find-card', 'FT-3');
  expect(state.urls.some((u) => /\/api\/v1\/index\?since=10&epoch=e1$/.test(u))).toBe(true);

  // a restore or a model change: a new epoch drops the old copy; a person row
  // that a server sent anyway is not kept
  state.epoch = 'e2';
  state.items = state.items.filter((i) => i.id !== 'FT-2');
  state.items.push({ id: 'PE-1', kind: 'person', title: 'Synthetic person', tags: [], updated: 1, v: 'v:1', seq: 1 });
  await page.evaluate(() => dispatchEvent(new Event('online')));
  await expect.poll(() => state.urls.some((u) => /\/api\/v1\/index\?since=11&epoch=e1$/.test(u))).toBe(true);
  await box.fill('porch');
  await expect(dlg.locator('[data-find-card]')).toHaveCount(0);
  await box.fill('synthetic person');
  await expect(dlg.locator('[data-find-card]')).toHaveCount(0);
  await box.fill('lamp');
  await expect(dlg.locator('[data-find-card]')).toHaveAttribute('data-find-card', 'FT-3');
});

test('the Search screen is the same box', async ({ page }) => {
  await openShell(page, '/search');
  const box = page.getByRole('main').getByRole('searchbox', { name: 'Search' });
  await box.fill('generator');
  await expect(page.getByRole('main').locator('[data-find-card]')).toHaveCount(1);
});

test('a failed capture keeps its key for a retry of the same text, and warns when the text changes', async ({ page }) => {
  const state = await openShell(page, '/');
  const { dlg, box } = await openFind(page);
  await box.fill('order a synthetic bulb');
  await page.route('**/api/v1/capture', (r) => r.abort('internetdisconnected'));
  await dlg.getByRole('button', { name: 'Capture it' }).click();
  await expect(dlg.getByRole('alert')).toContainText('Trying again is safe');
  // other text: a new try, with a warning about the first
  await box.fill('order a synthetic switch');
  await expect(dlg.getByText('may have been filed')).toBeVisible();
  // the first text again: same key, no warning, and the server files it once
  await box.fill('order a synthetic bulb');
  await expect(dlg.getByText('may have been filed')).toHaveCount(0);
  await page.unroute('**/api/v1/capture');
  await dlg.getByRole('button', { name: /Capture it|Try again/ }).click();
  await expect(dlg.getByRole('status').filter({ hasText: 'Captured' })).toBeVisible();
  const keys = state.bodies
    .filter((b) => b.includes('order a synthetic bulb'))
    .map((b) => (JSON.parse(b) as { idempotency_key: string }).idempotency_key);
  expect(keys).toHaveLength(2);
  expect(keys[0]).toBe(keys[1]);
  expect(state.captured.size).toBe(1);
});

test('signing out empties the copy on the device', async ({ page }) => {
  const state = await openShell(page, '/more');
  await expect.poll(() => idb(page)).toEqual({ rows: 3, marker: 1 });
  state.signedIn = false; // the session ended on the server
  await page.getByRole('button', { name: /Security/ }).click();
  await expect(page).toHaveURL(/\/signin$/);
  await expect.poll(() => idb(page)).toEqual({ rows: 0, marker: 0 });
});

test('an index answer that arrives after sign-out writes nothing', async ({ page }) => {
  let release = () => {};
  const gate = new Promise<void>((r) => (release = r));
  const state = await openShell(page, '/more', { indexGate: gate });
  // the first sync is on the wire and held
  await expect.poll(() => state.calls.includes('GET /index')).toBe(true);
  state.signedIn = false;
  await page.getByRole('button', { name: /Security/ }).click();
  await expect(page).toHaveURL(/\/signin$/);
  // the old request now gets a good answer (it arrived while signed in)
  release();
  await page.waitForTimeout(500);
  expect(await idb(page)).toEqual({ rows: 0, marker: 0 });
});

test('the marker is written only after the last page', async ({ page }) => {
  let release = () => {};
  const gate = new Promise<void>((r) => (release = r));
  const state = await openShell(page, '/', { pageSize: 2, laterPageGate: gate });
  // page one is in: its rows are kept, but there is no marker yet
  await expect.poll(() => idb(page)).toEqual({ rows: 2, marker: 0 });
  expect(state.urls.some((u) => /\/api\/v1\/index\?after=2$/.test(u))).toBe(true);
  release();
  await expect.poll(() => idb(page)).toEqual({ rows: 3, marker: 1 });
});

test('a change notice during a walk owes one more pass', async ({ page }) => {
  let release = () => {};
  const gate = new Promise<void>((r) => (release = r));
  const state = await openShell(page, '/', { indexGate: gate });
  await expect.poll(() => state.calls.filter((c) => c === 'GET /index').length).toBe(1);
  await page.evaluate(() => dispatchEvent(new Event('online')));
  release();
  await expect.poll(() => state.calls.filter((c) => c === 'GET /index').length).toBeGreaterThanOrEqual(2);
});

test('words in a body are found by the server, grouped, marked and opened', async ({ page }) => {
  await openShell(page, '/');
  const asked: string[] = [];
  await page.route('**/api/v1/search?*', (r) => {
    asked.push(new URL(r.request().url()).search);
    return r.fulfill({
      json: {
        jump: null,
        groups: [
          {
            type: 'tickets',
            count: 1,
            hits: [
              { id: 'FT-2', kind: 'task', title: 'Synthetic porch', status: 'open', open: true, where: 'comment', snippet: 'the synthetic gasket leaks', marks: [[14, 20]] },
            ],
          },
        ],
      },
    });
  });
  const { dlg, box } = await openFind(page);
  await box.fill('gasket leaks');
  const hit = dlg.locator('[data-find-hit]');
  await expect(hit).toContainText('comment: the synthetic gasket leaks');
  await expect(hit.locator('mark')).toHaveText('gasket');
  await expect(dlg.locator('[data-find-group="tickets"]')).toContainText('Tickets 1');
  expect(asked.at(-1)).toBe('?q=gasket%20leaks');
  await hit.click();
  await expect(page).toHaveURL(/\/i\/FT-2$/);
});

test('with no connection the box says only titles are searched', async ({ page }) => {
  await openShell(page, '/');
  await page.route('**/api/v1/search?*', (r) => r.abort('internetdisconnected'));
  const { dlg, box } = await openFind(page);
  await box.fill('generator');
  await expect(dlg.locator('[data-find-card]')).toHaveCount(1);
  await expect(dlg.getByText('only ids, titles and tags')).toBeVisible();
});

test('a chosen filter is asked of the server and survives a reload', async ({ page }) => {
  await openShell(page, '/search');
  const asked: string[] = [];
  await page.route('**/api/v1/search?*', (r) => {
    asked.push(new URL(r.request().url()).search);
    return r.fulfill({ json: { jump: null, groups: [] } });
  });
  const box = page.getByRole('searchbox', { name: 'Search' });
  await box.fill('gasket');
  await page.locator('[data-find-type="assets"]').click();
  await page.locator('[data-find-state="open"]').click();
  await expect(page).toHaveURL(/\/search\?q=gasket&in=assets&state=open$/);
  await expect.poll(() => asked.at(-1)).toBe('?q=gasket&types=assets&state=open');
  await page.reload();
  await expect(page.locator('[data-find-type="assets"]')).toHaveAttribute('aria-pressed', 'true');
});

test('the / key opens Search, and is a plain character while typing', async ({ page }) => {
  await openShell(page, '/');
  await page.keyboard.press('/');
  await expect(page).toHaveURL(/\/search$/);
  const box = page.getByRole('searchbox', { name: 'Search' });
  await expect(box).toBeFocused();
  await page.keyboard.type('a/b');
  await expect(box).toHaveValue('a/b');
});

test('a hit in a comment opens the item at that comment', async ({ page }) => {
  await openShell(page, '/');
  await page.route('**/api/v1/search?*', (r) =>
    r.fulfill({
      json: {
        jump: null,
        groups: [
          {
            type: 'tickets',
            count: 1,
            hits: [{ id: 'FT-26', kind: 'task', title: 'Synthetic pump', status: 'open', open: true, where: 'comment', anchor: 'c3', snippet: 'float switch', marks: [] }],
          },
        ],
      },
    }),
  );
  const { dlg, box } = await openFind(page);
  await box.fill('float switch');
  await dlg.locator('[data-find-hit="FT-26"]').click();
  await expect(page).toHaveURL(/\/i\/FT-26#c3$/);
  // the comment sits in a folded run of agent entries: it is opened and shown
  await expect(page.locator('[data-comment="3"]')).toBeInViewport();
});

test('a search that finds nothing says so above Capture this', async ({ page }) => {
  await openShell(page, '/');
  await page.route('**/api/v1/search?*', (r) => r.fulfill({ json: { jump: null, groups: [] } }));
  const { dlg, box } = await openFind(page);
  await box.fill('zzqqxx');
  await expect(dlg.getByTestId('find-nothing')).toHaveText('Nothing found.');
  await expect(dlg.locator('[data-find-capture]')).toBeVisible();
  const above = await dlg.getByTestId('find-nothing').evaluate((e) => e.nextElementSibling?.hasAttribute('data-find-capture'));
  expect(above).toBe(true);
});

test('regression_2010_search_address: /search?q= runs, and typing keeps the address in step without new steps', async ({ page }) => {
  await openShell(page, '/');
  await page.route('**/api/v1/search?*', (r) => {
    const hit = { id: 'CDX-9', kind: 'article', title: 'Synthetic `stat` page', status: null, open: true, where: 'Caveats:', snippet: 'Synthetic words.', marks: [] };
    return r.fulfill({ json: { jump: null, groups: [{ type: 'codex', count: 1, hits: [hit] }] } });
  });
  await page.goto('/search?q=generator%20oil');
  const box = page.getByRole('searchbox', { name: 'Search' });
  await expect(box).toHaveValue('generator oil');
  await expect(page.locator('[data-find-card]')).toHaveAttribute('data-find-card', 'FT-1');
  const hit = page.locator('[data-find-hit="CDX-9"]');
  // regression_2010_snippet_leftovers: one colon, no backticks
  await expect(hit).toContainText('Synthetic stat page');
  await expect(hit).toContainText('Caveats: Synthetic words.');
  await expect(hit).not.toContainText('::');
  const steps = await page.evaluate(() => history.length);
  await box.fill('gasket');
  await expect(page).toHaveURL(/\/search\?q=gasket$/);
  await box.fill('');
  await expect(page).toHaveURL(/\/search$/);
  expect(await page.evaluate(() => history.length)).toBe(steps);
  await page.goBack();
  await expect(page).toHaveURL(/\/$/);
});
