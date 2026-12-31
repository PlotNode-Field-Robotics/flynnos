import { expect, test } from './fixtures';
import { LINK, addVirtualAuthenticator, mockApi, newState } from './mockapi';

// Opening a loose file in the page (FT-2010): words are words, never markup.

test.use({ baseURL: 'http://localhost:4173' });

const HTML = 'a'.repeat(64);
const MD = 'b'.repeat(64);
const ZIP = 'd'.repeat(64);
const row = (hex: string, name: string, mime: string) => ({
  blob: `blob:sha256:${hex}`, names: [name], name_hidden: false, never_used: true, from: null, mime, size: 100, uploaded: { at: 1_760_000_000_000, by: 'desk-a' },
});

test('a text file opens as words, Markdown is drawn, a zip has no Open', async ({ page }) => {
  const files = [row(HTML, 'page.html', 'text/plain'), row(MD, 'note.md', 'text/plain'), row(ZIP, 'parts.zip', 'application/zip')];
  await mockApi(page, newState({ loose: { files, total: 3, never: 3, hidden: 0 } }));
  await page.route('**/api/v1/owner/files/*', (route) =>
    route.fulfill({ contentType: 'application/octet-stream', body: route.request().url().endsWith(HTML) ? '<img src=x onerror="window.__pwned=1">' : '# Synthetic heading' }),
  );
  await addVirtualAuthenticator(page);
  await page.goto(`/enrol#${LINK}`);
  await page.getByLabel('Name this device').fill('Synthetic test phone');
  await page.getByRole('button', { name: 'Make the passkey' }).click();
  await expect(page.getByRole('heading', { name: 'Home' })).toBeVisible();
  await page.goto('/codex');
  await page.getByRole('button', { name: /files? waits? for a page/ }).click();
  const list = page.getByTestId('loose-files');

  await list.getByRole('button', { name: 'Open page.html' }).click();
  const html = list.locator(`[data-loose="${HTML}"]`).getByTestId('loose-view');
  await expect(html.locator('pre')).toHaveText('<img src=x onerror="window.__pwned=1">');
  await expect(html.locator('img')).toHaveCount(0);
  expect(await page.evaluate(() => (window as unknown as { __pwned?: number }).__pwned)).toBeUndefined();

  await list.getByRole('button', { name: 'Open note.md' }).click();
  await expect(list.locator(`[data-loose="${MD}"]`).getByRole('heading', { name: 'Synthetic heading' })).toBeVisible();
  await expect(list.getByRole('button', { name: 'Open parts.zip' })).toHaveCount(0);
});
