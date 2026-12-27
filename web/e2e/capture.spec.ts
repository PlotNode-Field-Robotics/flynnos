import { expect, openShell, test } from './fixtures';
import { mockApi } from './mockapi';
import type { Page } from '@playwright/test';

// Portal stage 4: the Capture screen and its offline queue. The server is the
// mock in mockapi.ts; every text here is synthetic. "Offline" is the capture
// route failing at the network (a later route wins over the mock), and "back
// online" is that route going away and the browser's own `online` event.

interface Held {
  n: number;
  text: string;
  key: string;
  state: string;
}

async function offline(page: Page) {
  await page.route('**/api/v1/capture', (r) => r.abort('internetdisconnected'));
}

async function online(page: Page) {
  await page.unroute('**/api/v1/capture');
  await page.evaluate(() => window.dispatchEvent(new Event('online')));
}

/** What the capture queue holds on this device (its own database, not the index's). */
async function held(page: Page): Promise<Held[]> {
  return page.evaluate(async () => {
    const dbs = await indexedDB.databases();
    if (!dbs.some((d) => d.name === 'flynn-capture')) return [];
    return new Promise<Held[]>((resolve) => {
      const open = indexedDB.open('flynn-capture');
      open.onsuccess = () => {
        const db = open.result;
        if (!db.objectStoreNames.contains('queue')) {
          db.close();
          return resolve([]);
        }
        const all = db.transaction('queue', 'readonly').objectStore('queue').getAll();
        all.onsuccess = () => {
          db.close();
          resolve(all.result as Held[]);
        };
      };
      open.onerror = () => resolve([]);
    });
  });
}

/**
 * Wait until this device's queue holds exactly these texts. The waiting list
 * shows an entry from memory a moment before its database write lands, so a
 * test that reads the database once, reloads or leaves the page waits on this.
 */
async function stored(page: Page, texts: string[]) {
  await expect.poll(async () => (await held(page)).map((h) => h.text)).toEqual(texts);
}

async function capture(page: Page, text: string) {
  await page.getByRole('textbox', { name: 'Capture a thought' }).fill(text);
  await page.getByRole('button', { name: 'Capture it' }).click();
}

test('online, one press files it with no kind and nothing waits', async ({ page }) => {
  const state = await openShell(page, '/capture');
  await capture(page, 'buy a synthetic fuse');
  await expect(page.getByRole('status').filter({ hasText: 'Captured as FT-900' })).toBeVisible();
  await expect(page.getByRole('textbox', { name: 'Capture a thought' })).toHaveValue('');
  await expect(page.getByRole('heading', { name: /Waiting to send/ })).toHaveCount(0);
  expect(state.captureLog).toHaveLength(1);
  const body = JSON.parse(state.bodies.find((b) => b.includes('buy a synthetic fuse')) ?? '{}') as Record<string, unknown>;
  expect(Object.keys(body).sort()).toEqual(['idempotency_key', 'subject']);
  await stored(page, []);
});

test('offline captures wait, then are sent once, in order, with the keys they were made with', async ({ page }) => {
  const state = await openShell(page, '/capture');
  await offline(page);
  await capture(page, 'first synthetic note');
  await expect(page.getByRole('heading', { name: 'Waiting to send (1)' })).toBeVisible();
  await capture(page, 'second synthetic note');
  await expect(page.getByRole('heading', { name: 'Waiting to send (2)' })).toBeVisible();
  await expect(page.locator('[data-capture-waiting] li')).toHaveText(['first synthetic note', 'second synthetic note']);
  expect(state.captureLog).toHaveLength(0);

  // on this device, in its own database, each with its own key
  await stored(page, ['first synthetic note', 'second synthetic note']);
  const before = await held(page);
  expect(before.map((h) => h.text)).toEqual(['first synthetic note', 'second synthetic note']);
  expect(new Set(before.map((h) => h.key)).size).toBe(2);

  await online(page);
  await expect(page.getByRole('heading', { name: /Waiting to send/ })).toHaveCount(0);
  expect(state.captureLog).toEqual([
    { subject: 'first synthetic note', key: before[0]!.key },
    { subject: 'second synthetic note', key: before[1]!.key },
  ]);
  expect(state.captured.size).toBe(2);
  await stored(page, []);
});

test('the index database is never touched by the queue', async ({ page }) => {
  await openShell(page, '/capture');
  await offline(page);
  await capture(page, 'kept apart');
  await expect(page.getByRole('heading', { name: 'Waiting to send (1)' })).toBeVisible();
  const names = await page.evaluate(async () => (await indexedDB.databases()).map((d) => d.name).sort());
  expect(names).toContain('flynn-capture');
  const inIndex = await page.evaluate(
    () =>
      new Promise<boolean>((resolve) => {
        const open = indexedDB.open('flynn-index');
        open.onsuccess = () => {
          const names = [...open.result.objectStoreNames];
          open.result.close();
          resolve(names.includes('queue'));
        };
        open.onerror = () => resolve(false);
      }),
  );
  expect(inIndex).toBe(false);
});

test('the queue survives a reload and is sent afterwards', async ({ page }) => {
  const state = await openShell(page, '/capture');
  await offline(page);
  await capture(page, 'survives a reload');
  await expect(page.getByRole('heading', { name: 'Waiting to send (1)' })).toBeVisible();
  // the heading shows from memory; reload only once the entry is on the device,
  // or a fast reload can beat the database write (a race in the test, not a loss)
  await stored(page, ['survives a reload']);
  await page.reload();
  await expect(page.getByRole('heading', { name: 'Waiting to send (1)' })).toBeVisible();
  await expect(page.locator('[data-capture-waiting] li')).toHaveText(['survives a reload']);
  expect(state.captureLog).toHaveLength(0);
  await online(page);
  await expect(page.getByRole('heading', { name: /Waiting to send/ })).toHaveCount(0);
  expect(state.captureLog.map((c) => c.subject)).toEqual(['survives a reload']);
});

test('"Send now" tries again at once', async ({ page }) => {
  const state = await openShell(page, '/capture');
  await offline(page);
  await capture(page, 'send me now');
  await expect(page.getByRole('status').filter({ hasText: 'cannot be reached' })).toBeVisible();
  await page.unroute('**/api/v1/capture');
  await page.getByRole('button', { name: 'Send now' }).click();
  await expect(page.getByRole('heading', { name: /Waiting to send/ })).toHaveCount(0);
  expect(state.captured.size).toBe(1);
});

test('a replay (200) counts as sent, but a 409 is a refusal kept to edit or discard', async ({ page }) => {
  const state = await openShell(page, '/capture', { captureConflict: ['conflicted note'] });
  // two entries left from before: the server already has the first by its key,
  // and answers 409 (nothing written) to the second
  state.captured.set('portal-cap-seeded-1', 'FT-700');
  await page.evaluate(async () => {
    await new Promise<void>((resolve, reject) => {
      const open = indexedDB.open('flynn-capture', 1);
      open.onupgradeneeded = () => open.result.createObjectStore('queue', { keyPath: 'n' });
      open.onsuccess = () => {
        const tx = open.result.transaction('queue', 'readwrite');
        const s = tx.objectStore('queue');
        s.put({ n: 1, text: 'replayed note', key: 'portal-cap-seeded-1', state: 'waiting', why: null });
        s.put({ n: 2, text: 'conflicted note', key: 'portal-cap-seeded-2', state: 'waiting', why: null });
        tx.oncomplete = () => {
          open.result.close();
          resolve();
        };
        tx.onerror = () => reject(new Error('seed failed'));
      };
      open.onerror = () => reject(new Error('seed failed'));
    });
  });
  await page.reload();
  await expect(page.getByRole('heading', { name: /Waiting to send/ })).toHaveCount(0);
  // the replay is gone; the 409 is kept as refused, with the server's reason
  await expect(page.getByRole('heading', { name: 'Refused (1)' })).toBeVisible();
  await expect(page.locator('[data-capture-refused] li')).toContainText('conflicted note');
  await expect(page.locator('[data-capture-refused] li')).toContainText('idempotency_key_reused');
  expect(state.captureLog).toEqual([
    { subject: 'replayed note', key: 'portal-cap-seeded-1' },
    { subject: 'conflicted note', key: 'portal-cap-seeded-2' },
  ]);
  await expect.poll(async () => (await held(page)).map((h) => [h.text, h.state])).toEqual([['conflicted note', 'refused']]);
  // edit: it comes back to the box; sent again it gets a new key
  await page.getByRole('button', { name: 'Edit: conflicted note' }).click();
  await expect(page.getByRole('textbox', { name: 'Capture a thought' })).toHaveValue('conflicted note');
  await stored(page, []);
});

test('a refusal is shown and kept to edit or discard, and does not block the next one', async ({ page }) => {
  const state = await openShell(page, '/capture', { captureRefuse: ['refuse me', 'refuse me too'] });
  await capture(page, 'refuse me');
  await expect(page.getByRole('alert').filter({ hasText: 'The server refused it' })).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Refused (1)' })).toBeVisible();
  await expect(page.getByRole('heading', { name: /Waiting to send/ })).toHaveCount(0);

  // a later capture still goes
  await capture(page, 'fine note');
  await expect(page.getByRole('status').filter({ hasText: 'Captured as' })).toBeVisible();
  expect(state.captured.size).toBe(1);

  // the refused one is kept across a reload, and not sent again
  await page.reload();
  await expect(page.getByRole('heading', { name: 'Refused (1)' })).toBeVisible();
  expect(state.captureLog.filter((c) => c.subject === 'refuse me')).toHaveLength(1);

  // edit: back in the box, out of the list; changed text goes through
  await page.getByRole('button', { name: 'Edit: refuse me' }).click();
  const box = page.getByRole('textbox', { name: 'Capture a thought' });
  await expect(box).toHaveValue('refuse me');
  await expect(page.getByRole('heading', { name: /Refused/ })).toHaveCount(0);
  await box.fill('now acceptable');
  await page.getByRole('button', { name: 'Capture it' }).click();
  await expect(page.getByRole('status').filter({ hasText: 'Captured as' })).toBeVisible();
  expect(state.captured.size).toBe(2);

  // discard: gone for good
  await capture(page, 'refuse me too');
  await expect(page.getByRole('heading', { name: 'Refused (1)' })).toBeVisible();
  await page.getByRole('button', { name: 'Discard: refuse me too' }).click();
  await expect(page.getByRole('heading', { name: /Refused/ })).toHaveCount(0);
  await stored(page, []);
});

test('signing out warns that unsent captures will be lost, and Cancel keeps them', async ({ page }) => {
  const state = await openShell(page, '/capture');
  await offline(page);
  await capture(page, 'unsent one');
  await capture(page, 'unsent two');
  await expect(page.getByRole('heading', { name: 'Waiting to send (2)' })).toBeVisible();
  // both are written to this device before the page is left (the list shows them a moment before)
  await stored(page, ['unsent one', 'unsent two']);

  await page.goto('/security');
  // the page has settled (its lists are in) and the queue was read back
  await expect(page.getByText('Synthetic phone').first()).toBeVisible();
  await expect.poll(() => held(page)).toHaveLength(2);
  await page.getByRole('button', { name: 'Sign out', exact: true }).click();
  await expect(page.getByRole('alert').filter({ hasText: '2 unsent captures will be lost' })).toBeVisible();
  // still signed in; nothing was called
  expect(state.calls).not.toContain('POST /auth/signout');
  await page.getByRole('button', { name: 'Cancel' }).click();
  await expect(page.getByRole('alert').filter({ hasText: 'will be lost' })).toHaveCount(0);
  expect((await held(page)).map((h) => h.text)).toEqual(['unsent one', 'unsent two']);

  // sign out for real: the queue is cleared, after the warning
  await page.getByRole('button', { name: 'Sign out', exact: true }).click();
  await page.getByRole('button', { name: 'Sign out and lose them' }).click();
  await expect(page.getByRole('button', { name: 'Sign in with a passkey' })).toBeVisible();
  expect(state.calls).toContain('POST /auth/signout');
  await expect.poll(() => held(page)).toEqual([]);
});

test('signing out with nothing unsent needs no warning', async ({ page }) => {
  const state = await openShell(page, '/security');
  await page.getByRole('button', { name: 'Sign out', exact: true }).click();
  await expect(page.getByRole('button', { name: 'Sign in with a passkey' })).toBeVisible();
  expect(state.calls).toContain('POST /auth/signout');
});

test('being signed out by the server keeps the queue, and it goes after the next sign-in', async ({ page }) => {
  const state = await openShell(page, '/capture');
  await offline(page);
  await capture(page, 'kept through sign-in');
  await expect(page.getByRole('heading', { name: 'Waiting to send (1)' })).toBeVisible();
  // the session ends on the server's side
  state.signedIn = false;
  await page.unroute('**/api/v1/capture');
  await page.evaluate(() => window.dispatchEvent(new Event('online')));
  await expect(page.getByRole('button', { name: 'Sign in with a passkey' })).toBeVisible();
  // the 'online' send can answer 401 before the entry's write lands: wait for
  // it on the device before reading it or reloading
  await stored(page, ['kept through sign-in']);
  expect(state.captured.size).toBe(0);
  // signed in again (the mock's sign-in needs a passkey, so flip it and reload)
  state.signedIn = true;
  await page.goto('/capture');
  await expect(page.getByRole('heading', { name: /Waiting to send/ })).toHaveCount(0);
  // the flush finishes after the heading goes; wait for the server to see it
  await expect.poll(() => state.captured.size).toBe(1);
});

/** A second tab of the same browser (same device database), offline, with the queue read. */
async function secondTab(page: Page, state: Parameters<typeof mockApi>[1], count: number) {
  const other = await page.context().newPage();
  await other.addInitScript(() => sessionStorage.setItem('flynnos-boot-seen', '1'));
  await mockApi(other, state);
  await offline(other);
  await other.goto('/capture');
  await expect(other.getByRole('heading', { name: `Waiting to send (${count})` })).toBeVisible();
  return other;
}

test('a capture one tab already sent is not sent again by another tab', async ({ page }) => {
  const state = await openShell(page, '/capture');
  await offline(page);
  await capture(page, 'sent by the first tab');
  await stored(page, ['sent by the first tab']);
  const other = await secondTab(page, state, 1);
  await online(page);
  await expect(page.getByRole('heading', { name: /Waiting to send/ })).toHaveCount(0);
  await stored(page, []);
  await online(other);
  await expect(other.getByRole('heading', { name: /Waiting to send/ })).toHaveCount(0);
  expect(state.captureLog.map((c) => c.subject)).toEqual(['sent by the first tab']);
});

test('captures thrown away by signing out in one tab are not sent by another', async ({ page }) => {
  const state = await openShell(page, '/capture');
  await offline(page);
  await capture(page, 'thrown away');
  await stored(page, ['thrown away']);
  const other = await secondTab(page, state, 1);
  await page.goto('/security');
  await expect(page.getByText('Synthetic phone').first()).toBeVisible();
  await page.getByRole('button', { name: 'Sign out', exact: true }).click();
  await page.getByRole('button', { name: 'Sign out and lose them' }).click();
  await expect.poll(() => held(page)).toEqual([]);
  // signed in again elsewhere; the second tab still has it in memory
  state.signedIn = true;
  await online(other);
  await expect(other.getByRole('heading', { name: /Waiting to send/ })).toHaveCount(0);
  expect(state.captureLog).toHaveLength(0);
});

test('a send that never answers is given up and the capture keeps waiting', async ({ page }) => {
  await page.clock.install();
  await openShell(page, '/capture');
  let asked = 0;
  // no answer, ever
  await page.route('**/api/v1/capture', () => {
    asked += 1;
  });
  await capture(page, 'hung on the way');
  await expect.poll(() => asked).toBe(1);
  await page.clock.fastForward(31_000);
  await expect(page.getByRole('status').filter({ hasText: 'cannot be reached' })).toBeVisible();
  await stored(page, ['hung on the way']);
});

test('the Capture page has the same Note or Ticket choice as the + dialog (FT-1677)', async ({ page }) => {
  const state = await openShell(page, '/capture');
  const choice = page.getByRole('main').getByRole('radiogroup', { name: 'Save as' });
  await expect(choice.getByRole('radio', { name: /Ticket/ })).toBeChecked();
  await choice.getByRole('radio', { name: /^Note/ }).click();
  // a note may be longer than an idea's one line
  const long = 'synthetic note '.repeat(10).trim();
  await capture(page, long);
  await expect(page.getByRole('status').filter({ hasText: 'a note on Notes' })).toBeVisible();
  expect(state.captureLog).toMatchObject([{ subject: long, as: 'note' }]);
});

test('an idea typed on several lines goes as one, a note keeps them (FT-1677)', async ({ page }) => {
  const state = await openShell(page, '/capture');
  await capture(page, 'first line\n\tsecond line');
  await expect(page.getByRole('status').filter({ hasText: 'Captured as' })).toBeVisible();
  await page.getByRole('main').getByRole('radio', { name: /^Note/ }).click();
  await capture(page, 'first line\nsecond line');
  await expect(page.getByRole('status').filter({ hasText: 'a note on Notes' })).toBeVisible();
  expect(state.captureLog.map((c) => c.subject)).toEqual(['first line second line', 'first line\nsecond line']);
});
