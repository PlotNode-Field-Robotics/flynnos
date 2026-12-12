import { expect, openShell, test } from './fixtures';

// Portal stage 8: the Codex article reader at /i/CDX-1 (read only). The API is
// the mock (synthetic data); the real route, its allowlist and its scrubbing
// are tested in Rust (crates/flynnosd/src/portal_item.rs).

const T0 = Date.UTC(2026, 11, 1, 12, 0, 0);
const HASH_A = 'aa'.repeat(32);
const HASH_B = 'bb'.repeat(32);

const article = {
  id: 'CDX-1',
  kind: 'article',
  v: 'v:3',
  title: 'Synthetic inverter manual notes',
  created: T0,
  updated: T0 + 3_600_000,
  closed: null,
  provenance: { by: 'desk-a', prov: 'agent' },
  fields: [],
  parent: null,
  children: [],
  links: [],
  history: [],
  article: {
    type: 'manual',
    area: 'solar.synthetic',
    why: 'Kept so the settings are one page away',
    body: [
      '# Wiring',
      '',
      'Connect the **synthetic** cable first, then `test` it.',
      '<script>window.__pwned = 1</script><img src=x onerror="window.__pwned = 2">',
      '',
      '- first step',
      '- second step',
      '',
      'See [the vendor](https://example.test/page) and [bad](javascript:window.__pwned=3).',
    ].join('\n'),
    notes: 'A side note.',
    tags: ['solar', 'synthetic'],
    need: ['a synthetic cable'],
    applies: { model: 'SYN-100', hw_rev: 'B' },
    claims: [
      { text: 'Maximum input is 500 V', mark: 'tested', applies: { model: 'SYN-100', firmware: '3.2' }, source: 'manual p. 4', at: T0 },
      { text: 'Fan runs at idle', mark: 'source-says', applies: {}, source: null, at: null },
      { text: 'Seen with the lid off', mark: 'flynn-saw', applies: {}, source: null, at: null },
      { text: 'Sources disagree on the fuse size', mark: 'disputed', applies: {}, source: 'forum post', at: null },
      { text: 'Stored with an odd mark', mark: null, applies: {}, source: null, at: null },
    ],
    pinned: true,
    favorite: false,
    label: null,
    files: [
      {
        name: 'manual.pdf',
        blob: `blob:sha256:${HASH_B}`,
        size: 2_621_440,
        mime: 'application/pdf',
        at: T0 + 1000,
        by: 'desk-a',
        caption: 'Vendor manual, second printing',
        versions: 2,
        older: [{ blob: `blob:sha256:${HASH_A}`, size: 1_048_576, mime: 'application/pdf', at: T0, by: 'desk-a', caption: null }],
      },
      { name: 'wiring.png', blob: `blob:sha256:${'cc'.repeat(32)}`, size: 512, mime: 'image/png', at: T0, by: 'flynn', caption: null, versions: 1, older: [] },
    ],
    current: 3,
    versions: [
      { v: 3, t: T0 + 3_600_000, by: 'flynn', prov: 'flynn', what: 'changed', fields: ['body'] },
      { v: 2, t: T0 + 1_800_000, by: 'desk-a', prov: 'agent', what: 'tagged', fields: ['tags'] },
      { v: 1, t: T0, by: 'desk-a', prov: 'agent', what: 'created', fields: [] },
    ],
  },
};

const open = (page: Parameters<typeof openShell>[0], detail: unknown = article) =>
  openShell(page, '/i/CDX-1', { detail: { 'CDX-1': detail } });

test('an article reads in a column of about 640 px, with its header facts', async ({ page }) => {
  await open(page);
  await expect(page.getByRole('heading', { level: 1, name: 'Synthetic inverter manual notes' })).toBeVisible();
  await expect(page.getByTestId('article-type')).toHaveText('manual');
  await expect(page.getByTestId('article-why')).toContainText('settings are one page away');
  await expect(page.getByTestId('article-applies')).toHaveText('Applies to SYN-100, rev B');
  // an article keeps its reader: the ticket editor (FT-542) is not offered here
  await expect(page.getByRole('main').getByRole('button', { name: /^Edit/ })).toHaveCount(0);
  await expect(page.getByTestId('close-toggle')).toHaveCount(0);
  const box = await page.getByTestId('article-body').boundingBox();
  expect(box).not.toBeNull();
  expect(box!.width).toBeLessThanOrEqual(641);
  // a wide screen gets the ~640 px column; a phone gets nearly its full width
  const vw = page.viewportSize()!.width;
  expect(box!.width).toBeGreaterThan(Math.min(400, vw - 48));
  await expect(page.getByTestId('article-body').getByRole('heading', { name: 'Wiring' })).toBeVisible();
  await expect(page.getByTestId('article-body').locator('strong')).toHaveText('synthetic');
  await expect(page.getByTestId('article-body').locator('li')).toHaveCount(2);
});

test('markup and scripts in the body stay inert text', async ({ page }) => {
  await open(page);
  const body = page.getByTestId('article-body');
  await expect(body).toContainText('<script>window.__pwned = 1</script>');
  await expect(body.locator('script, img')).toHaveCount(0);
  // a javascript: link keeps its words and drops the link; an https one stays
  await expect(body.getByRole('link')).toHaveCount(1);
  await expect(body.getByRole('link', { name: 'the vendor' })).toHaveAttribute('href', 'https://example.test/page');
  await expect(body).toContainText('bad');
  expect(await page.evaluate(() => (window as unknown as { __pwned?: number }).__pwned)).toBeUndefined();
});

test('every claim shows its mark as a visible label', async ({ page }) => {
  await open(page);
  const claims = page.getByTestId('claim');
  await expect(claims).toHaveCount(5);
  await expect(page.getByTestId('claim-mark')).toHaveText(['Tested', 'Source says', 'Flynn saw', 'Disputed', 'Unmarked']);
  await expect(claims.nth(0)).toContainText('Maximum input is 500 V');
  await expect(claims.nth(0)).toContainText('Applies to SYN-100, firmware 3.2');
  await expect(claims.nth(0)).toContainText('Source: manual p. 4');
  await expect(claims.nth(3)).toHaveAttribute('data-mark', 'disputed');
});

test('the attachment strip lists files, with versions for a repeated name', async ({ page }) => {
  await open(page);
  const strip = page.getByTestId('attachments');
  await expect(strip.locator('li[data-file]')).toHaveCount(2);
  const pdf = strip.locator('[data-file="manual.pdf"]');
  await expect(pdf).toContainText('2.5 MB');
  await expect(pdf.getByTestId('file-versions')).toHaveText('2 versions');
  await expect(pdf).toContainText('Vendor manual, second printing');
  await pdf.getByText('Older versions').click();
  await expect(pdf).toContainText('1.0 MB');
  await expect(strip.locator('[data-file="wiring.png"]')).toContainText('1 version');
  // no download link is drawn: the Portal has no file route yet
  await expect(strip.getByRole('link')).toHaveCount(0);
});

test('the versions list marks the current one and who wrote each', async ({ page }) => {
  await open(page);
  const rows = page.getByTestId('version-row');
  await expect(rows).toHaveCount(3);
  await expect(rows.nth(0)).toContainText('v3');
  await expect(rows.nth(0)).toContainText('Changed: body');
  await expect(rows.nth(0)).toContainText('current');
  await expect(rows.nth(1)).toContainText('Agent, desk-a');
  await expect(rows.nth(2)).toContainText('Created');
  await expect(rows.nth(2)).not.toContainText('current');
});

test('an article with nothing but a title says so and invents nothing', async ({ page }) => {
  const bare = {
    ...article,
    article: { ...article.article, body: null, notes: null, why: null, area: null, tags: [], need: [], applies: {}, claims: [], files: [], versions: [], pinned: false },
  };
  await open(page, bare);
  await expect(page.getByText('This article has no body text.')).toBeVisible();
  await expect(page.getByTestId('attachments')).toHaveCount(0);
  await expect(page.getByTestId('claim')).toHaveCount(0);
  await expect(page.getByText('No text versions are recorded.')).toBeVisible();
});

test('a phone shows the column at the screen width', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 800 });
  await open(page);
  const box = await page.getByTestId('article-body').boundingBox();
  expect(box!.width).toBeLessThanOrEqual(390);
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth);
  expect(overflow).toBe(false);
});

const withBody = (body: string) => ({ ...article, article: { ...article.article, body } });

test('hostile link forms never become links', async ({ page }) => {
  const body = [
    '[a](JaVaScRiPt:window.__pwned=1)',
    '[b](&#106;avascript:window.__pwned=2)',
    '[c](\tjavascript:window.__pwned=3)',
    '[d](\u0001javascript:window.__pwned=4)',
    '[e](//evil.test/x)',
    '[f](data:text/html,x)',
    '[g [h]](https://example.test/nested)',
    '![i](http://t.test/img.png)',
    '[ok](https://example.test/fine)',
  ].join('\n\n');
  await open(page, withBody(body));
  const main = page.getByTestId('article-body');
  await expect(main).toContainText('ok');
  // only the plain http(s) links are links; an image form is at most a link, never an image
  const hrefs = await main.locator('a').evaluateAll((as) => as.map((a) => a.getAttribute('href')));
  expect(hrefs.sort()).toEqual(['http://t.test/img.png', 'https://example.test/fine']);
  await expect(main.locator('img, script, iframe')).toHaveCount(0);
  // a refused link keeps its words as plain text and loses the address
  for (const label of ['a', 'b', 'e', 'f']) {
    await expect(main.locator('p', { hasText: new RegExp(`^${label}$`) })).toHaveCount(1);
  }
  expect(await page.evaluate(() => (window as unknown as { __pwned?: number }).__pwned)).toBeUndefined();
});

test('a large hostile body renders quickly', async ({ page }) => {
  // 64 KB of unmatched markers, in one paragraph and in many lines
  const one = '[`*'.repeat(21_000);
  const many = Array.from({ length: 2_000 }, () => '[x `y *z').join('\n');
  const start = Date.now();
  await open(page, withBody(`${one}\n\n${many}`));
  await expect(page.getByTestId('article-body')).toBeVisible();
  await expect(page.getByTestId('claim')).toHaveCount(5);
  expect(Date.now() - start).toBeLessThan(5_000);
});
