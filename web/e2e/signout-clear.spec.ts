import type { BrowserContext, Page } from '@playwright/test';
import { expect, openShell, test } from './fixtures';
import { mockApi, type MockState } from './mockapi';

// FT-2010 follow-up: signed out means the saved copies are gone, also when the
// follow-up check fails, the tab closes mid-clear, or another tab signed out.

const OWED = 'flynnos-clear-owed';
const UNSENT = 'flynnos-clear-unsent';
const owed = (page: Page) => page.evaluate((k) => localStorage.getItem(k), OWED);
const unsent = (page: Page) => page.evaluate((k) => localStorage.getItem(k), UNSENT);

const WARNING = 'could not be removed';
const DRAFT = 'flynnos-mark-draft';

/** One synthetic capture and one synthetic mark change that were never sent. */
const seedUnsent = (page: Page) =>
  page.evaluate(async () => {
    const put = (name: string, stores: string[], value: unknown) =>
      new Promise<void>((resolve) => {
        const open = indexedDB.open(name, 1);
        open.onupgradeneeded = () => {
          for (const s of stores) open.result.createObjectStore(s, s === 'queue' ? { keyPath: 'n' } : undefined);
        };
        open.onsuccess = () => {
          const tx = open.result.transaction('queue', 'readwrite');
          tx.objectStore('queue').put(value);
          tx.oncomplete = () => {
            open.result.close();
            resolve();
          };
        };
      });
    await put('flynn-capture', ['queue'], { n: 1, text: 'synthetic unsent', key: 'key-synthetic-1', state: 'refused', why: 'synthetic' });
    await put('flynn-marks', ['queue', 'copy'], { n: 1, id: 'synthetic-mark', op: 'create' });
  });

/** How many unsent captures and mark changes this device holds. */
const queued = (page: Page) =>
  page.evaluate(async () => {
    const count = (db: string) =>
      new Promise<number>((resolve) => {
        const open = indexedDB.open(db);
        open.onupgradeneeded = () => open.transaction?.abort();
        open.onerror = () => resolve(0);
        open.onsuccess = () => {
          const req = open.result.transaction('queue', 'readonly').objectStore('queue').count();
          req.onsuccess = () => {
            open.result.close();
            resolve(req.result);
          };
        };
      });
    return { captures: await count('flynn-capture'), marks: await count('flynn-marks') };
  });

/** How many rows the Find index and the offline articles hold on this device. */
const saved = (page: Page) =>
  page.evaluate(async () => {
    const count = (db: string, store: string) =>
      new Promise<number>((resolve) => {
        const open = indexedDB.open(db);
        open.onupgradeneeded = () => open.transaction?.abort();
        open.onerror = () => resolve(0);
        open.onsuccess = () => {
          const req = open.result.transaction(store, 'readonly').objectStore(store).count();
          req.onsuccess = () => {
            open.result.close();
            resolve(req.result);
          };
        };
      });
    return { rows: await count('flynn-index', 'rows'), articles: await count('flynn-offline-articles', 'articles') };
  });

/** One synthetic article in the offline copy, as an opened Codex page would leave it. */
const keep = (page: Page) =>
  page.evaluate(
    () =>
      new Promise<void>((resolve) => {
        const open = indexedDB.open('flynn-offline-articles', 1);
        open.onupgradeneeded = () => open.result.createObjectStore('articles', { keyPath: 'id' });
        open.onsuccess = () => {
          const tx = open.result.transaction('articles', 'readwrite');
          tx.objectStore('articles').put({
            id: 'CDX-1',
            title: 'Synthetic kept article',
            provenance: { by: 'synthetic', prov: 'agent' },
            updated: 1,
            kept: 1,
            article: {},
          });
          tx.oncomplete = () => {
            open.result.close();
            resolve();
          };
        };
      }),
  );

/** While the flag `test-clear` is set, clearing a store hangs ("hang") or fails ("fail"). */
const breakClear = (page: Page) =>
  page.addInitScript(() => {
    const clear = IDBObjectStore.prototype.clear;
    IDBObjectStore.prototype.clear = function (this: IDBObjectStore) {
      const how = localStorage.getItem('test-clear');
      if (how === 'fail') throw new DOMException('synthetic', 'UnknownError');
      if (how !== 'hang') return clear.call(this);
      // requests that never stop keep the transaction open until the page goes
      const spin = () => {
        this.count().onsuccess = spin;
      };
      spin();
      return this.count();
    };
  });

const api = '**/api/v1/**';

async function goOfflineAndReload(page: Page) {
  await page.route(api, (r) => r.abort('failed'));
  await page.reload();
  await expect(page.getByRole('status')).toContainText('Cannot reach the server');
}

async function signOutByButton(page: Page) {
  await page.getByRole('button', { name: 'Sign out', exact: true }).click();
}

async function readyOnSecurity(page: Page) {
  const state = await openShell(page, '/more');
  await expect.poll(async () => (await saved(page)).rows).toBe(3);
  await keep(page);
  await page.getByRole('button', { name: /Security/ }).click();
  await expect(page.getByRole('button', { name: 'Sign out', exact: true })).toBeVisible();
  return state;
}

test('sign out clears the copies even when the server cannot be asked again', async ({ page }) => {
  await readyOnSecurity(page);
  // the sign-out itself answers; the session check after it does not
  await page.route('**/api/v1/auth/security', (r) => r.abort('failed'));
  await signOutByButton(page);
  await expect(page).toHaveURL(/\/signin$/);
  await expect.poll(() => saved(page)).toEqual({ rows: 0, articles: 0 });
  await expect.poll(() => owed(page)).toBeNull();
});

test('a clear cut off by closing the page is finished before anything saved is shown', async ({ page }) => {
  await breakClear(page);
  await readyOnSecurity(page);
  await page.evaluate(() => localStorage.setItem('test-clear', 'hang'));
  await signOutByButton(page);
  await expect(page).toHaveURL(/\/signin$/);
  expect(await owed(page)).not.toBeNull();
  // the page goes while the clear is still running; next time there is no server
  await page.evaluate(() => localStorage.removeItem('test-clear'));
  await goOfflineAndReload(page);
  await expect.poll(() => saved(page)).toEqual({ rows: 0, articles: 0 });
  await expect(page.getByTestId('offline-shelf')).toHaveCount(0);
  await expect.poll(() => owed(page)).toBeNull();
});

test('copies that cannot be removed are said so and never listed', async ({ page }) => {
  await breakClear(page);
  await readyOnSecurity(page);
  await page.evaluate(() => localStorage.setItem('test-clear', 'fail'));
  await signOutByButton(page);
  const warning = page.getByRole('alert').filter({ hasText: WARNING });
  await expect(warning).toBeVisible();
  // noted as signed out on purpose, so a later start drops the unsent too
  expect(await unsent(page)).not.toBeNull();
  await goOfflineAndReload(page);
  await expect(warning).toBeVisible();
  await expect(page.getByTestId('offline-shelf')).toHaveCount(0);
  expect((await saved(page)).articles).toBe(1);
  expect(await owed(page)).not.toBeNull();
  // once the disk answers, the next start finishes the job
  await page.evaluate(() => localStorage.removeItem('test-clear'));
  await page.reload();
  await expect.poll(() => saved(page)).toEqual({ rows: 0, articles: 0 });
  await expect(warning).toHaveCount(0);
  await expect.poll(() => unsent(page)).toBeNull();
});

test('signing out in one tab drops the saved content shown in another', async ({ page, context }) => {
  const state = await readyOnSecurity(page);
  // the other tab has no server, so only the first tab can tell it
  const other = await context.newPage();
  await other.addInitScript(() => sessionStorage.setItem('flynnos-boot-seen', '1'));
  await mockApi(other, state);
  await other.route(api, (r) => r.abort('failed'));
  await other.goto('/');
  await expect(other.getByTestId('offline-shelf')).toContainText('Synthetic kept article');
  await signOutByButton(page);
  await expect(other.getByRole('status')).toContainText('Signed out');
  await expect(other.getByTestId('offline-shelf')).toHaveCount(0);
});

// The note is written by hand here, so only the start's own finishing of it can
// clear anything: with no server, nothing ever says "signed out".
for (const onPurpose of [true, false]) {
  test(`a start with no server finishes a clear still owed${onPurpose ? ', unsent things too' : ' and keeps the unsent'}`, async ({ page }) => {
    await readyOnSecurity(page);
    await seedUnsent(page);
    await page.evaluate(
      ([o, u, p]) => {
        localStorage.setItem(o!, 'synthetic');
        if (p) localStorage.setItem(u!, '1');
      },
      [OWED, UNSENT, onPurpose ? '1' : ''],
    );
    await goOfflineAndReload(page);
    await expect.poll(() => saved(page)).toEqual({ rows: 0, articles: 0 });
    await expect.poll(() => owed(page)).toBeNull();
    const left = onPurpose ? 0 : 1;
    await expect.poll(() => queued(page)).toEqual({ captures: left, marks: left });
    expect(await unsent(page)).toBeNull();
  });
}

test('a start waits for an owed clear, and not for ever', async ({ page }) => {
  await breakClear(page);
  const state = await readyOnSecurity(page);
  await page.evaluate((k) => {
    localStorage.setItem(k, 'synthetic');
    localStorage.setItem('test-clear', 'hang');
  }, OWED);
  state.signedIn = false;
  let asked = 0;
  page.on('request', (r) => {
    if (r.url().endsWith('/api/v1/auth/security')) asked += 1;
  });
  await page.reload();
  await page.waitForTimeout(2000);
  expect(asked).toBe(0);
  await expect(page.getByRole('alert').filter({ hasText: WARNING })).toBeVisible({ timeout: 10_000 });
  await expect.poll(() => asked).toBeGreaterThan(0);
});

test('a clear that hangs right after sign-out is said', async ({ page }) => {
  await breakClear(page);
  await readyOnSecurity(page);
  await page.evaluate(() => localStorage.setItem('test-clear', 'hang'));
  await signOutByButton(page);
  await expect(page.getByRole('alert').filter({ hasText: WARNING })).toBeVisible({ timeout: 10_000 });
  expect(await owed(page)).not.toBeNull();
});

test('a note left by a failed clear goes once someone is signed in', async ({ page }) => {
  await breakClear(page);
  await readyOnSecurity(page);
  await page.evaluate((k) => {
    localStorage.setItem(k, 'synthetic');
    localStorage.setItem('test-clear', 'fail');
  }, OWED);
  // the disk answers again only after the start has given up on it
  await page.route('**/api/v1/auth/security', async (r) => {
    await page.evaluate(() => localStorage.removeItem('test-clear'));
    await r.fallback();
  });
  await page.reload();
  await expect.poll(() => owed(page)).toBeNull();
});

test('a sign-out whose answer is lost is said, and trying again finishes it', async ({ page }) => {
  const state = await readyOnSecurity(page);
  // words not sent yet, so the button asks first
  await page.evaluate((k) => localStorage.setItem(k, JSON.stringify([{ k: 'page:synthetic', target: 'synthetic', mark: null, text: 'synthetic words' }])), DRAFT);
  let tries = 0;
  await page.route('**/api/v1/auth/signout', (r) => {
    tries += 1;
    if (tries === 1) return r.abort('failed');
    // the first try did end the session
    state.signedIn = false;
    return r.fulfill({ status: 401, json: { error: 'sign_in_required' } });
  });
  await signOutByButton(page);
  const lose = page.getByRole('button', { name: 'Sign out and lose them' });
  await lose.click();
  await expect(page.getByRole('alert').filter({ hasText: 'could not be confirmed' })).toBeVisible();
  await expect(page.getByText('Nothing changed')).toHaveCount(0);
  await lose.click();
  await expect(page).toHaveURL(/\/signin$/);
  await expect.poll(() => saved(page)).toEqual({ rows: 0, articles: 0 });
  // signed out on purpose, not merely expired: what was not sent is gone
  await expect.poll(() => page.evaluate((k) => localStorage.getItem(k), DRAFT)).toBeNull();
});

/** A second tab of the same browser, on the same mock server. */
async function secondTab(context: BrowserContext, state: MockState, path: string) {
  const other = await context.newPage();
  await other.addInitScript(() => sessionStorage.setItem('flynnos-boot-seen', '1'));
  await mockApi(other, state);
  await other.goto(path);
  return other;
}

test('a signed-in second tab is signed out too, and keeps no draft', async ({ page, context }) => {
  const state = await readyOnSecurity(page);
  const other = await secondTab(context, state, '/notes');
  await other.getByRole('main').getByRole('button', { name: 'New note' }).click();
  await other.getByRole('main').getByRole('textbox', { name: 'Note', exact: true }).fill('a synthetic unsaved note');
  await signOutByButton(page);
  await expect(other).toHaveURL(/\/signin$/);
  expect(await other.evaluate(() => sessionStorage.getItem('flynnos.notes.draft'))).toBeNull();
  // and neither tab puts anything back
  await page.waitForTimeout(1000);
  expect(await saved(page)).toEqual({ rows: 0, articles: 0 });
});

test('a browser that allows no database has nothing to warn about', async ({ page }) => {
  await page.addInitScript(() => {
    IDBFactory.prototype.open = () => {
      throw new DOMException('synthetic', 'SecurityError');
    };
  });
  await openShell(page, '/more');
  await page.getByRole('button', { name: /Security/ }).click();
  await signOutByButton(page);
  await expect(page).toHaveURL(/\/signin$/);
  await expect.poll(() => owed(page)).toBeNull();
  await expect(page.getByRole('alert').filter({ hasText: WARNING })).toHaveCount(0);
});
