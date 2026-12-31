import type { Page } from '@playwright/test';
import { expect, openShell, test } from './fixtures';
import { mockApi } from './mockapi';

// FT-2010 follow-up: signed out means the saved copies are gone, also when the
// follow-up check fails, the tab closes mid-clear, or another tab signed out.

const OWED = 'flynnos-clear-owed';
const owed = (page: Page) => page.evaluate((k) => localStorage.getItem(k), OWED);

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
  const warning = page.getByRole('alert').filter({ hasText: 'could not be removed' });
  await expect(warning).toBeVisible();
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
