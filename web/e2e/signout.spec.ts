import { expect, openShell, test } from './fixtures';

// FT-2010: the copies on this device are cleared once when the server says
// signed out. The effect that does it once re-ran itself until Svelte threw.

test('a sign-out clears the device copies once, with no effect loop', async ({ page }) => {
  await page.addInitScript(() => {
    const w = window as unknown as { __clears: string[] };
    w.__clears = [];
    const clear = IDBObjectStore.prototype.clear;
    IDBObjectStore.prototype.clear = function (this: IDBObjectStore) {
      w.__clears.push(this.name);
      return clear.call(this);
    };
  });
  const state = await openShell(page, '/');
  // leave the app first: a request of the old page answered "signed out" would
  // start a clear of its own, which the next load then rightly finishes
  await page.goto('about:blank');
  state.signedIn = false;
  await page.goto('/');
  await expect(page.getByRole('status')).toContainText('Signed out');
  // the offline articles are cleared by the same run of the effect as clearIndex,
  // and, unlike the index's writes, a repeat of it is not dropped: one clear, one run
  const clears = () => page.evaluate(() => (window as unknown as { __clears: string[] }).__clears.filter((n) => n === 'articles').length);
  await expect.poll(clears).toBeGreaterThan(0);
  await page.waitForTimeout(1000);
  expect(await clears()).toBe(1);
});
