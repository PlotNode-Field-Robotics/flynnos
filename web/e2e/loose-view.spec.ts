import type { Page } from '@playwright/test';
import { expect, openShell, test } from './fixtures';
import { HOSTILE_MD, WIDE_MD, expectInert, noOverflowAround } from './hostile';

// Opening a loose file in the page (FT-2010), in every browser and width.

/** Served by scripts/serve-dist.mjs with the daemon's own loose-file headers. */
const PICTURE = '3'.repeat(64);
const FILE = 'e'.repeat(64);
const PNG_1PX = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=', 'base64');

const row = (hex: string, name: string, mime: string) => ({
  blob: `blob:sha256:${hex}`, names: [name], name_hidden: false, never_used: true, from: null, mime, size: 100, uploaded: { at: 1_760_000_000_000, by: 'desk-a' },
});

/** The list of files on nothing, holding this one. */
async function openList(page: Page, file: ReturnType<typeof row>) {
  await openShell(page, '/codex', { loose: { files: [file], total: 1, never: 1, hidden: 0 } });
  await page.getByRole('button', { name: /files? waits? for a page/ }).click();
  return page.getByTestId('loose-files');
}

const drawn = (img: ReturnType<Page['locator']>) => expect.poll(() => img.evaluate((el) => (el as HTMLImageElement).naturalWidth)).toBeGreaterThan(0);
/** A PDF page is on its canvas at the picture's own width (an untouched canvas is 300 wide). */
const painted = (frame: ReturnType<Page['locator']>) => expect.poll(() => frame.locator('canvas').evaluate((el) => (el as HTMLCanvasElement).width)).toBe(1);

test('a loose picture is drawn although the server sends it as a download', async ({ page }) => {
  const list = await openList(page, row(PICTURE, 'photo.png', 'image/png'));
  // past the mock, to the stand-in server: a real answer with real headers
  await page.route(`**/api/v1/owner/files/${PICTURE}`, (route) => route.continue());
  const answered = page.waitForResponse((r) => r.url().endsWith(PICTURE));
  await list.getByRole('button', { name: 'Open photo.png' }).click();
  const headers = (await answered).headers();
  expect(headers['content-type']).toBe('application/octet-stream');
  expect(headers['content-disposition']).toContain('attachment');
  expect(headers['x-content-type-options']).toBe('nosniff');
  const img = list.getByTestId('loose-view').getByRole('img', { name: 'photo.png' });
  await expect(img).toBeVisible();
  await drawn(img);
  await expect(list.getByRole('alert')).toHaveCount(0);
});

test('a loose PDF pages forward, and a page the worker was too busy for is asked again', async ({ page }) => {
  const list = await openList(page, row(FILE, 'manual.pdf', 'application/pdf'));
  // busy once for the first ask, and once for page 2
  const busy = new Set(['1', '2']);
  await page.route('**/api/v1/owner/files/*', (route) => {
    const n = new URL(route.request().url()).searchParams.get('page') ?? '';
    if (busy.delete(n)) return route.fulfill({ status: 503, contentType: 'application/json', body: '{"error":"unavailable"}' });
    return route.fulfill({ status: 200, contentType: 'image/png', headers: { 'x-page-count': '2', 'x-content-type-options': 'nosniff', 'cache-control': 'private, no-store' }, body: PNG_1PX });
  });
  await list.getByRole('button', { name: 'Open manual.pdf' }).click();
  const view = list.getByTestId('loose-view');
  await expect(view.getByRole('alert')).toBeVisible();
  await view.getByRole('button', { name: 'Try again' }).click();
  await expect(view).toContainText('Page 1 of 2');
  await painted(view.getByRole('img', { name: 'Page 1 of manual.pdf' }));
  await view.getByRole('button', { name: 'Next page' }).click();
  await view.getByRole('button', { name: 'Try again' }).click();
  await expect(view).toContainText('Page 2 of 2');
  await painted(view.getByRole('img', { name: 'Page 2 of manual.pdf' }));
});

test('a loose PDF page is asked for once, not once for the count and again to show it', async ({ page }) => {
  const list = await openList(page, row(FILE, 'manual.pdf', 'application/pdf'));
  const asked: string[] = [];
  await page.route('**/api/v1/owner/files/*', (route) => {
    asked.push(new URL(route.request().url()).search);
    return route.fulfill({ status: 200, contentType: 'image/png', headers: { 'x-page-count': '2' }, body: PNG_1PX });
  });
  await list.getByRole('button', { name: 'Open manual.pdf' }).click();
  const view = list.getByTestId('loose-view');
  await painted(view.getByRole('img', { name: 'Page 1 of manual.pdf' }));
  expect(asked).toEqual(['?page=1&w=1200']);
  await view.getByRole('button', { name: 'Next page' }).click();
  await painted(view.getByRole('img', { name: 'Page 2 of manual.pdf' }));
  expect(asked).toEqual(['?page=1&w=1200', '?page=2&w=1200']);
});

test('a hostile loose Markdown file is inert', async ({ page }) => {
  const outside: string[] = [];
  page.on('request', (r) => {
    if (new URL(r.url()).hostname === 'example.test') outside.push(r.url());
  });
  const list = await openList(page, row(FILE, 'note.md', 'text/plain'));
  await page.route('**/api/v1/owner/files/*', (route) => route.fulfill({ contentType: 'application/octet-stream', body: HOSTILE_MD }));
  await list.getByRole('button', { name: 'Open note.md' }).click();
  await expectInert(page, list.getByTestId('loose-view'));
  expect(outside).toEqual([]);
});

test('an open loose file does not run off a phone', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 800 });
  const list = await openList(page, row(FILE, 'note.md', 'text/plain'));
  await page.route('**/api/v1/owner/files/*', (route) => route.fulfill({ contentType: 'application/octet-stream', body: WIDE_MD }));
  await list.getByRole('button', { name: 'Open note.md' }).click();
  const view = list.getByTestId('loose-view');
  await expect(view).toContainText('end of the wide file');
  await noOverflowAround(page, view);
});
