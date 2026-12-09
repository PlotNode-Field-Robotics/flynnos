import { expect, openShell, test } from './fixtures';

test('the installed shell opens with no network', async ({ page, context }) => {
  await page.goto('/');
  // wait for the worker to be active and to have cached the shell
  await page.evaluate(async () => {
    const reg = await navigator.serviceWorker.ready;
    if (!reg.active) throw new Error('no active worker');
  });
  await page.reload(); // now controlled by the worker
  await context.setOffline(true);
  await page.reload();
  await openShell(page);
  await expect(page.getByRole('heading', { name: 'Home' })).toBeVisible();
  // and says so: the door is not reachable, nothing is made up
  await expect(page.getByText('Not reachable')).toBeVisible();
  await context.setOffline(false);
});

test('the worker caches the shell only: never the API, the stream or /trial', async ({ page }) => {
  await page.goto('/');
  await page.evaluate(async () => {
    await navigator.serviceWorker.ready;
  });
  const cached = await page.evaluate(async () => {
    const urls: string[] = [];
    for (const name of await caches.keys()) {
      for (const r of await (await caches.open(name)).keys()) urls.push(new URL(r.url).pathname);
    }
    return urls;
  });
  expect(cached).toContain('/index.html');
  for (const u of cached) expect(u).not.toMatch(/^\/(api|events|trial)/);
});
