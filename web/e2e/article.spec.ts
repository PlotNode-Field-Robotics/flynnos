import { expect, openMenu, openShell, test } from './fixtures';
import { HOSTILE_MD, expectInert, noOverflowAround, WIDE_MD } from './hostile';
import { mockApi, newState, type MockState } from './mockapi';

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

test('an article reads like a Wikipedia page: header, infobox, body', async ({ page }) => {
  await open(page);
  await expect(page.getByRole('heading', { level: 1, name: 'Synthetic inverter manual notes' })).toBeVisible();
  await expect(page.getByTestId('article-type')).toHaveText('manual');
  await expect(page.getByTestId('article-why')).toContainText('settings are one page away');
  await expect(page.getByTestId('article-applies')).toHaveText('Applies to SYN-100, rev B');
  // an article keeps its reader: the ticket editor (FT-542) is not offered here
  await expect(page.getByRole('main').getByRole('button', { name: /^Edit/ })).toHaveCount(0);
  await expect(page.getByTestId('close-toggle')).toHaveCount(0);
  // the infobox: the one attached picture is the main one, and the page's own facts
  const box = page.getByTestId('infobox');
  await expect(box.getByTestId('hero')).toBeVisible();
  await expect(box).toContainText('wiring.png');
  await expect(box).toContainText('SYN-100');
  await expect(box).toContainText('solar.synthetic');
  await expect(page.getByTestId('article-body').getByRole('heading', { name: 'Wiring' })).toBeVisible();
  await expect(page.getByTestId('article-body').locator('strong')).toHaveText('synthetic');
  await expect(page.getByTestId('article-body').locator('li')).toHaveCount(2);
  // the text keeps a readable measure
  const p = await page.getByTestId('article-body').locator('p').first().boundingBox();
  expect(p!.width).toBeLessThanOrEqual(46 * 16 + 1);
});

test('the rail holds the contents, the mark tally and show for my unit when the page is wide', async ({ page }) => {
  await open(page);
  const rail = page.getByRole('navigation', { name: 'Contents and facts', exact: true });
  // the rail follows the article's own box (a container query), not the window
  const wide = await page.getByTestId('article').evaluate((e) => e.clientWidth >= 860);
  if (!wide) {
    await expect(rail).toBeHidden();
    return;
  }
  await expect(rail.getByRole('link', { name: 'Wiring' })).toBeVisible();
  await expect(rail.getByRole('link', { name: 'Claims (5)' })).toBeVisible();
  const tally = page.getByTestId('tally');
  await expect(tally).toContainText('Source says');
  await expect(tally).toContainText('Unmarked');
  // a fact for another firmware is dimmed, never hidden
  await page.getByTestId('my-unit').getByLabel('Firmware').selectOption('3.2');
  await expect(page.getByTestId('claim').nth(0)).not.toHaveClass(/dim/);
  await page.getByTestId('my-unit').getByLabel('Model').selectOption('SYN-100');
  await expect(page.getByTestId('claim')).toHaveCount(5);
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

test('the files list the documents, with versions for a repeated name; pictures are on the page', async ({ page }) => {
  await open(page);
  const strip = page.getByTestId('attachments');
  // the picture is drawn on the page (infobox, lightbox), not listed as a file
  await expect(strip.locator('li[data-file]')).toHaveCount(1);
  const pdf = strip.locator('[data-file="manual.pdf"]');
  await expect(pdf).toContainText('2.5 MB');
  await expect(pdf.getByTestId('file-versions')).toHaveText('2 versions');
  await expect(pdf).toContainText('Vendor manual, second printing');
  await pdf.getByText('Older versions').click();
  await expect(pdf).toContainText('1.0 MB');
  await expect(pdf.getByRole('link', { name: 'manual.pdf' })).toHaveAttribute('href', `/api/v1/blob/${HASH_B}`);
  await expect(strip).toContainText('Plus 1 picture');
});

test('regression_2010_no doubled chip, caption or Files heading, and Codex stays lit', async ({ page }) => {
  await open(page, {
    ...article,
    article: {
      ...article.article,
      tags: ['solar.synthetic', 'synthetic'],
      body: ['## Files', '', 'Synthetic list.', '', '![wiring.png](file:wiring.png)'].join('\n'),
    },
  });
  await expect(page.getByTestId('article').locator('.chip', { hasText: 'solar.synthetic' })).toHaveCount(1);
  await expect(page.getByTestId('article-body').locator('figure')).toHaveCount(1);
  await expect(page.getByTestId('article-body').locator('figcaption')).toHaveCount(0);
  await expect(page.getByTestId('article').getByRole('heading', { name: 'Files', exact: true })).toHaveCount(1);
  await expect(page.getByTestId('attachments').getByRole('heading', { name: 'Attachments' })).toBeVisible();
  const nav = await openMenu(page);
  await expect(nav.locator('a[aria-current="page"]')).toHaveAttribute('data-menu', 'codex');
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

// C6 (FT-1033): history, word diff and rollback
const articleNow = article.article;
const v1 = {
  id: 'CDX-1',
  at: 1,
  current: 3,
  t: T0,
  by: 'desk-a',
  prov: 'agent',
  title: 'Synthetic inverter notes',
  article: {
    ...articleNow,
    body: '# Wiring\n\nConnect the cable first, then `test` it.',
    tags: ['solar'],
    claims: articleNow.claims.slice(0, 2),
    current: 1,
    files: [{ ...articleNow.files[0]!, blob: `blob:sha256:${HASH_A}`, size: 1_048_576, versions: 1, older: [] }],
  },
};
const openHistory = (page: Parameters<typeof openShell>[0], floor: number | null = 3) =>
  openShell(page, '/i/CDX-1', { detail: { 'CDX-1': { ...article, article: { ...article.article, rollback_floor: floor } } }, detailAt: { 'CDX-1@1': v1 } });

test('compare shows a word diff field by field, and an old version reads whole with its files then', async ({ page }) => {
  await openHistory(page);
  const hist = page.getByTestId('article-history');
  await expect(hist.getByRole('heading', { name: 'History' })).toBeVisible();
  const rows = page.getByTestId('version-row');
  await rows.nth(2).getByTestId('compare').click();
  const diff = page.getByTestId('diff');
  await expect(diff).toContainText('Changes from v1 to v3');
  const body = diff.locator('[data-field="body"]');
  await expect(body.locator('ins')).toContainText(['**synthetic**']);
  await expect(diff.locator('[data-field="title"] ins')).toContainText('manual');
  await expect(diff.locator('[data-field="tags"] ins')).toContainText('synthetic');
  await expect(diff.locator('[data-field="files"]')).toContainText(HASH_A.slice(0, 8));
  // markup in the text is shown as words, never run
  expect(await page.evaluate(() => (window as unknown as { __pwned?: number }).__pwned)).toBeUndefined();
  await page.getByTestId('read-old').click();
  const old = page.getByTestId('old-version');
  await expect(old).toContainText('Connect the cable first');
  await expect(old.getByRole('link', { name: 'manual.pdf' })).toHaveAttribute('href', `/api/v1/blob/${HASH_A}`);
});

test('no rollback past Flynn\'s own edit: the page says why', async ({ page }) => {
  await openHistory(page, 3);
  await expect(page.getByTestId('rollback')).toHaveCount(0);
  await expect(page.getByTestId('rollback-floor')).toContainText('no further than v3');
});

test('a words article offers no rollback at all', async ({ page }) => {
  await openHistory(page, null);
  await expect(page.getByTestId('rollback')).toHaveCount(0);
  await expect(page.getByTestId('rollback-none')).toBeVisible();
});

test('roll back asks once, sends the server\'s op pinned to the version read, and reloads', async ({ page }) => {
  const state = await openHistory(page, 1);
  const rows = page.getByTestId('version-row');
  await expect(rows.nth(0).getByTestId('rollback')).toHaveCount(0);
  await rows.nth(1).getByTestId('rollback').click();
  await expect(page.getByTestId('rollback-confirm')).toContainText('writes a new version, v4');
  await page.getByTestId('rollback-yes').click();
  await expect(page.getByTestId('rollback-done')).toContainText('version 4 reads like version 2');
  const plan = state.commands.find((c) => c.mode === 'plan') as { ops: Record<string, unknown>[] };
  expect(plan.ops).toEqual([{ op: 'rollback_article', id: 'CDX-1', to: 2, expected_version: 'v:3' }]);
  await expect(rows.nth(0)).toContainText('v4');
  await expect(rows.nth(0)).toContainText('current');
});

test('the history and its diff fit a phone', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 800 });
  await openHistory(page, 1);
  await page.getByTestId('version-row').nth(2).getByTestId('compare').click();
  await expect(page.getByTestId('diff-field').first()).toBeVisible();
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth);
  expect(overflow).toBe(false);
});

test('an article with nothing but a title says so and invents nothing', async ({ page }) => {
  const bare = {
    ...article,
    article: { ...article.article, body: null, notes: null, why: null, area: null, tags: [], need: [], applies: {}, claims: [], files: [], versions: [], pinned: false },
  };
  await open(page, bare);
  await expect(page.getByText('This article has no body text.')).toBeVisible();
  await expect(page.getByTestId('attachments')).toHaveCount(0);
  // no picture: a plain tile says so, never a stand-in picture
  await expect(page.getByTestId('no-picture')).toHaveText(/No pictures attached/);
  await expect(page.getByTestId('infobox').locator('img')).toHaveCount(0);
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

// how fast it must be is checked without a stopwatch limit, in markdown.chromium.spec.ts
test('a large hostile body draws and the page still answers', async ({ page }) => {
  // 64 KB of unmatched markers, in one paragraph and in many lines
  const one = '[`*'.repeat(21_000);
  const many = Array.from({ length: 2_000 }, () => '[x `y *z').join('\n');
  await open(page, withBody(`${one}\n\n${many}\n\nthe last line`));
  await expect(page.getByTestId('article-body').getByText('the last line')).toBeVisible();
  await expect(page.getByTestId('claim')).toHaveCount(5);
  // a frame is still drawn: the main thread is not stuck
  await page.evaluate(() => new Promise((done) => requestAnimationFrame(done)));
});

const PHOTO = (name: string, hex: string) => ({
  name,
  blob: `blob:sha256:${hex}`,
  size: 2048,
  mime: 'image/jpeg',
  at: T0,
  by: 'desk-a',
  caption: null,
  versions: 1,
  older: [],
});

/** A 1x1 PNG for every picture request (the mock API has no files). */
const PNG_1PX = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=', 'base64');
/** Open the article with every picture answered (routed after the mock API, so this route wins). */
async function openWithPictures(page: Parameters<typeof openShell>[0], detail: unknown) {
  await mockApi(page, newState({ signedIn: true, detail: { 'CDX-1': detail } as MockState['detail'] }));
  await page.route('**/api/v1/blob/**', (r) => r.fulfill({ status: 200, contentType: 'image/png', body: PNG_1PX }));
  await page.goto('/i/CDX-1');
  await expect(page.getByRole('main')).toBeVisible();
}

test('file: pictures and galleries draw the attached files; a missing one is said plainly', async ({ page }) => {
  const body = [
    '## Front and back',
    '',
    '![Front panel](file:front.jpg)',
    '![Back panel](file:back.jpg)',
    '',
    '## Kit',
    '',
    ':::gallery',
    '![Leads](file:leads.jpg)',
    '![Tips](file:tips.jpg)',
    ':::',
    '',
    '![Not here](file:missing.jpg)',
  ].join('\n');
  const files = [PHOTO('back.jpg', 'b1'.repeat(32)), PHOTO('front.jpg', 'f1'.repeat(32)), PHOTO('leads.jpg', 'c1'.repeat(32)), PHOTO('tips.jpg', 'd1'.repeat(32))];
  await openWithPictures(page, { ...article, article: { ...article.article, body, files } });
  const main = page.getByTestId('article-body');
  const row = main.getByTestId('figures').first();
  await expect(row.locator('figure')).toHaveCount(2);
  await expect(row.locator('figcaption')).toHaveText(['Front panel', 'Back panel']);
  // each picture asks the server for a size variant first
  await expect(row.locator('img').first()).toHaveAttribute('src', `/api/v1/blob/${'f1'.repeat(32)}?w=1200`);
  await expect(main.getByTestId('gallery').locator('figure')).toHaveCount(2);
  await expect(main).toContainText('No picture named missing.jpg is attached');
  // the contents follow the body's sections
  await expect(main.getByRole('heading', { name: 'Kit' })).toBeVisible();
});

test('the lightbox walks every picture on the page and closes with Escape', async ({ page }) => {
  const body = ['![Front panel](file:front.jpg)', '', ':::gallery', '![Leads](file:leads.jpg)', ':::'].join('\n');
  const files = [PHOTO('front.jpg', 'f1'.repeat(32)), PHOTO('leads.jpg', 'c1'.repeat(32)), PHOTO('spare.jpg', 'e1'.repeat(32))];
  await openWithPictures(page, { ...article, article: { ...article.article, body, files } });
  await page.getByTestId('article-body').getByRole('button', { name: 'Open Front panel larger' }).click();
  const lb = page.getByTestId('lightbox');
  await expect(lb).toBeVisible();
  // the main picture comes first, then the text's, then the rest attached
  await expect(lb.locator('.count')).toHaveText(/of 3/);
  const first = await lb.locator('.count').textContent();
  await page.keyboard.press('ArrowRight');
  await expect(lb.locator('.count')).not.toHaveText(first ?? '');
  await page.keyboard.press('Escape');
  await expect(lb).toBeHidden();
});

test('two sources that give different values for one fact are flagged, and the chips filter the claims', async ({ page }) => {
  const claims = [
    { text: 'Reading speed is Low 4/s, Mid 16/s, High 65/s.', mark: 'source-says', applies: { model: 'SYN-100' }, source: 'https://vendor.test/manual.pdf (ch. 3)', at: null },
    { text: 'The product page gives 60 readings/s.', mark: 'source-says', applies: { model: 'SYN-100' }, source: 'https://vendor.test/product', at: null },
    { text: 'Display refresh is 3 per second.', mark: 'source-says', applies: {}, source: 'https://vendor.test/manual.pdf (ch. 6)', at: null },
    { text: 'Seen with the lid off', mark: 'flynn-saw', applies: {}, source: null, at: null },
  ];
  await open(page, { ...article, article: { ...article.article, claims } });
  const rows = page.getByTestId('claim');
  // 65 vs 60 from two documents; two chapters of one manual are not two sources
  await expect(page.getByTestId('claim-differ')).toHaveCount(2);
  await expect(rows.nth(1)).toContainText('Differs from');
  await expect(rows.nth(2).getByTestId('claim-differ')).toHaveCount(0);
  // a web source is a link to its address
  await expect(rows.nth(1).getByRole('link', { name: 'vendor.test' })).toHaveAttribute('href', 'https://vendor.test/product');
  await page.getByRole('button', { name: /^Sources differ/ }).click();
  await expect(rows).toHaveCount(2);
  await page.getByRole('button', { name: /^Flynn saw/ }).click();
  await expect(rows).toHaveCount(1);
  await page.getByRole('button', { name: /^All/ }).click();
  await expect(rows).toHaveCount(4);
});

// Codex C7 (FT-1034): PDFs as page pictures, and a claim that opens its PDF

async function openWithPdf(page: Parameters<typeof openShell>[0], claims: unknown[]) {
  const asked: string[] = [];
  await mockApi(page, newState({ signedIn: true, detail: { 'CDX-1': { ...article, article: { ...article.article, claims } } } as MockState['detail'] }));
  await page.route('**/api/v1/blob/**', async (r) => {
    const u = new URL(r.request().url());
    asked.push(u.pathname.slice(-6) + u.search);
    const n = Number(u.searchParams.get('page') ?? '0');
    if (n > 3) return r.fulfill({ status: 404, contentType: 'application/json', body: '{"error":"not_found"}' });
    await r.fulfill({ status: 200, contentType: 'image/png', headers: { 'x-page-count': '3' }, body: PNG_1PX });
  });
  await page.goto('/i/CDX-1');
  await expect(page.getByRole('main')).toBeVisible();
  return asked;
}

test('a PDF card shows its first page and opens the page viewer, which turns pages and stops at the last', async ({ page }) => {
  const asked = await openWithPdf(page, []);
  const card = page.locator('[data-file="manual.pdf"]');
  await expect(card.getByTestId('pdf-thumb').locator('img')).toHaveAttribute('src', `/api/v1/blob/${HASH_B}?page=1&w=400`);
  await card.getByTestId('pdf-read').click();
  const viewer = page.getByTestId('pdf-viewer');
  await expect(viewer).toBeVisible();
  await expect(viewer.getByTestId('pdf-page')).toHaveAttribute('src', `/api/v1/blob/${HASH_B}?page=1&w=1200`);
  await expect(viewer.getByTestId('pdf-count')).toHaveText('Page 1 of 3');
  await page.keyboard.press('ArrowRight');
  await expect(viewer.getByTestId('pdf-count')).toHaveText('Page 2 of 3');
  await viewer.getByRole('button', { name: 'Next page' }).click();
  await expect(viewer.getByTestId('pdf-count')).toHaveText('Page 3 of 3');
  await expect(viewer.getByRole('button', { name: 'Next page' })).toBeDisabled();
  await page.keyboard.press('ArrowRight');
  await expect(viewer.getByTestId('pdf-count')).toHaveText('Page 3 of 3');
  await page.keyboard.press('Escape');
  await expect(viewer).toBeHidden();
  // for the PDF only page pictures were asked for, never the file itself
  const forPdf = asked.filter((a) => a.startsWith('bbbbbb'));
  expect(forPdf.length).toBeGreaterThan(0);
  expect(forPdf.every((a) => a.includes('page='))).toBe(true);
});

test('a claim whose source names an attached PDF opens it at that page; a vague source opens nothing', async ({ page }) => {
  await openWithPdf(page, [
    { text: 'Fuse is 10 A', mark: 'source-says', applies: {}, source: 'manual.pdf p. 2', at: null },
    { text: 'Fan runs at idle', mark: 'source-says', applies: {}, source: 'manual p. 4', at: null },
  ]);
  const claims = page.getByTestId('claim');
  await expect(claims.nth(0).getByTestId('claim-pdf')).toHaveText('Open manual.pdf at page 2');
  await expect(claims.nth(1).getByTestId('claim-pdf')).toHaveCount(0);
  await claims.nth(0).getByTestId('claim-pdf').click();
  const viewer = page.getByTestId('pdf-viewer');
  await expect(viewer.getByTestId('pdf-count')).toHaveText('Page 2 of 3');
  await expect(viewer).toContainText('Fuse is 10 A');
});

// Codex C5 (FT-1032): the review bar and I've read it

const unread = { state: 'unchecked', v: 3, note: 'unchecked since v:1 (desk-a); flynn has not read it', since: 1, agents: ['desk-a'] };

async function openForReview(page: Parameters<typeof openShell>[0], review: unknown, answer: { status: number; body: unknown }) {
  const sent: unknown[] = [];
  await mockApi(page, newState({ signedIn: true, detail: { 'CDX-1': { ...article, article: { ...article.article, review } } } as MockState['detail'] }));
  await page.route('**/api/v1/items/CDX-1/reviewed', async (r) => {
    sent.push(r.request().postDataJSON());
    await r.fulfill({ status: answer.status, contentType: 'application/json', body: JSON.stringify(answer.body) });
  });
  await page.goto('/i/CDX-1');
  await expect(page.getByRole('main')).toBeVisible();
  return sent;
}

test('an article nobody has read says so, and I have read it writes a receipt for the version on screen', async ({ page }) => {
  const sent = await openForReview(page, unread, { status: 200, body: { outcome: 'applied' } });
  const bar = page.getByTestId('review');
  await expect(bar).toHaveAttribute('data-state', 'unchecked');
  await expect(page.getByTestId('review-state')).toContainText('Not checked by you yet');
  await expect(page.getByTestId('review-state')).toContainText('desk-a');
  await expect(bar).toContainText('5 claims');
  await expect(page.getByTestId('item-prov')).toContainText('version 3');
  await page.getByTestId('mark-read').click();
  await expect(page.getByTestId('review-msg')).toHaveText('Saved: you read version 3.');
  await expect(page.getByTestId('mark-read')).toBeDisabled();
  expect(sent).toHaveLength(1);
  const body = sent[0] as { version: number; idempotency_key: string };
  expect(body.version).toBe(3);
  expect(body.idempotency_key).toMatch(/^pv-/);
  expect(Object.keys(body).sort()).toEqual(['idempotency_key', 'version']);
});

test('a page changed while it was read saves nothing and says to read it again', async ({ page }) => {
  await openForReview(page, unread, { status: 409, body: { error: 'conflict', message: 'the article is at v:4' } });
  await page.getByTestId('mark-read').click();
  await expect(page.getByTestId('review-msg')).toContainText('nothing was saved');
  await expect(page.getByTestId('mark-read')).toBeEnabled();
});

test('a read version shows checked with no button; a later agent write shows what changed', async ({ page }) => {
  await openForReview(page, { state: 'checked', v: 3, note: 'checked: flynn read v:3', read: 3, by: 'flynn', read_at: T0 + 3_600_000 }, { status: 500, body: {} });
  await expect(page.getByTestId('review')).toHaveAttribute('data-state', 'checked');
  await expect(page.getByTestId('review-state')).toContainText('Checked: you read version 3');
  await expect(page.getByTestId('mark-read')).toHaveCount(0);
});

test('regression_2022_read_version_words: a version read before an agent changed it says which version it is now and who wrote last', async ({ page }) => {
  await openForReview(page, { state: 'unchecked', v: 3, note: 'x', read: 1, by: 'flynn', since: 2, agents: ['desk-a'] }, { status: 500, body: { error: 'internal' } });
  await expect(page.getByTestId('review-state')).toContainText('Changed since you read it');
  await expect(page.getByTestId('review-state')).toContainText('you read version 1, it is version 3 now; last changed by desk-a');
  await page.getByTestId('mark-read').click();
  await expect(page.getByTestId('review-msg')).toContainText('Not saved');
});

// Codex C8 (FT-1035): offline reading. An opened Codex article is kept on
// the device; with the server out of reach the sign-in page lists it and opens
// it read-only; the server saying signed out wipes the copy.
/** The ids this device keeps for offline reading (lib/offlineArticles.ts). */
const keptIds = (page: Parameters<typeof openShell>[0]) =>
  page.evaluate(
    () =>
      new Promise<string[]>((resolve) => {
        const open = indexedDB.open('flynn-offline-articles', 1);
        open.onupgradeneeded = () => open.result.createObjectStore('articles', { keyPath: 'id' });
        open.onerror = () => resolve([]);
        open.onsuccess = () => {
          const req = open.result.transaction('articles', 'readonly').objectStore('articles').getAllKeys();
          req.onsuccess = () => {
            open.result.close();
            resolve((req.result as string[]).sort());
          };
          req.onerror = () => resolve([]);
        };
      }),
  );

test('a kept article reads offline, read-only, and sign-out forgets it', async ({ page }) => {
  const state = await open(page);
  await expect(page.getByRole('heading', { name: 'Synthetic inverter manual notes' }).first()).toBeVisible();
  await expect.poll(() => keptIds(page)).toEqual(['CDX-1']);
  // the server goes away (registered last, so it wins over the mock)
  const away = (route: import('@playwright/test').Route) => route.abort('failed');
  await page.route('**/api/v1/**', away);
  await page.reload();
  await expect(page.getByRole('status')).toContainText('Cannot reach the server');
  const shelf = page.getByTestId('offline-shelf');
  await expect(shelf).toBeVisible();
  await shelf.getByTestId('offline-article').filter({ hasText: 'CDX-1' }).click();
  const reader = page.getByTestId('offline-reader');
  await expect(reader).toContainText('Offline copy, read-only');
  await expect(reader.getByRole('heading', { name: 'Synthetic inverter manual notes' }).first()).toBeVisible();
  // nothing that writes is offered
  await expect(reader.getByRole('button', { name: /read it|^Edit$|Photo|Roll back/ })).toHaveCount(0);
  await reader.getByRole('button', { name: 'Back' }).click();

  // back online, the session has ended: the copy is wiped
  await page.unroute('**/api/v1/**', away);
  state.signedIn = false;
  await page.reload();
  await expect(page.getByRole('status')).toContainText('Signed out');
  await expect.poll(() => keptIds(page)).toEqual([]);
  await page.route('**/api/v1/**', away);
  await page.reload();
  await expect(page.getByRole('status')).toContainText('Cannot reach the server');
  await expect(page.getByTestId('offline-shelf')).toHaveCount(0);
});

test('an attached Markdown file opens in the page, an HTML one as words (FT-2010)', async ({ page }) => {
  const file = (name: string, hex: string) => ({ name, blob: `blob:sha256:${hex}`, size: 40, mime: 'text/plain', at: T0, by: 'desk-a', caption: null, versions: 1, older: [] });
  const detail = { ...article, article: { ...article.article, files: [file('notes.md', HASH_A), file('page.html', HASH_B)] } };
  await open(page, detail);
  await page.route('**/api/v1/blob/*', (route) => route.fulfill({ contentType: 'text/plain', body: route.request().url().endsWith(HASH_A) ? '# Synthetic heading' : '<b>not bold</b>' }));
  const files = page.getByTestId('attachments');
  await files.getByRole('button', { name: 'Open notes.md' }).click();
  await expect(files.getByRole('heading', { name: 'Synthetic heading' })).toBeVisible();
  await files.getByRole('button', { name: 'Open page.html' }).click();
  await expect(files.locator('pre')).toHaveText('<b>not bold</b>');
});

test('a tag that repeats the area is drawn once (FT-2010)', async ({ page }) => {
  await open(page, { ...article, article: { ...article.article, area: 'solar', tags: ['Solar', 'bench'] } });
  // in any case: the area chip is the only one of the two
  const header = page.getByTestId('article-type').locator('..');
  await expect(header.getByText(/^solar$/i)).toHaveCount(1);
  await expect(header.getByText('bench', { exact: true })).toHaveCount(1);
});

test('the files entry says Attachments when the text has its own Files heading (FT-2010)', async ({ page }) => {
  await open(page, withBody('## Files\n\nSynthetic words about files.'));
  // the rail and the phone bar list the same sections; the rail may be hidden
  const contents = page.getByRole('navigation', { name: 'Contents and facts', exact: true, includeHidden: true });
  await expect(contents.getByRole('link', { name: 'Attachments', exact: true, includeHidden: true })).toHaveCount(1);
  await expect(contents.getByRole('link', { name: 'Files', exact: true, includeHidden: true })).toHaveCount(1);
});

test('the files entry is just Files otherwise (FT-2010)', async ({ page }) => {
  await open(page);
  const contents = page.getByRole('navigation', { name: 'Contents and facts', exact: true, includeHidden: true });
  await expect(contents.getByRole('link', { name: 'Files', exact: true, includeHidden: true })).toHaveCount(1);
  await expect(contents.getByRole('link', { name: 'Attachments', exact: true, includeHidden: true })).toHaveCount(0);
});

const attachedWords = (name: string, hex: string) => ({ name, blob: `blob:sha256:${hex}`, size: 40, mime: 'text/plain', at: T0, by: 'desk-a', caption: null, versions: 1, older: [] });
const withFiles = (files: unknown[]) => ({ ...article, article: { ...article.article, files } });

test('a hostile attached Markdown file is inert (FT-2010)', async ({ page }) => {
  const outside: string[] = [];
  page.on('request', (r) => {
    if (new URL(r.url()).hostname === 'example.test') outside.push(r.url());
  });
  await open(page, withFiles([attachedWords('notes.md', HASH_A)]));
  await page.route('**/api/v1/blob/*', (route) => route.fulfill({ contentType: 'text/plain', body: HOSTILE_MD }));
  await page.getByTestId('attachments').getByRole('button', { name: 'Open notes.md' }).click();
  await expectInert(page, page.getByTestId('loose-view'));
  expect(outside).toEqual([]);
});

test('a new version of an open attached file never keeps the old words (FT-2010)', async ({ page }) => {
  const review = { state: 'unchecked', v: 3, note: 'unchecked', since: 1, agents: ['desk-a'] };
  const at = (hex: string) => ({ ...article, article: { ...article.article, review, files: [attachedWords('notes.md', hex)] } });
  const state = await mockApi(page, newState({ signedIn: true, detail: { 'CDX-1': at(HASH_A) } as MockState['detail'] }));
  await page.route('**/api/v1/blob/*', (route) => route.fulfill({ contentType: 'text/plain', body: route.request().url().endsWith(HASH_A) ? 'the old words' : 'the new words' }));
  // saving the receipt makes the page read the item again, and it has changed
  await page.route('**/api/v1/items/CDX-1/reviewed', (route) => {
    state.detail = { 'CDX-1': at(HASH_B) } as MockState['detail'];
    return route.fulfill({ status: 200, contentType: 'application/json', body: '{"ok":true}' });
  });
  await page.goto('/i/CDX-1');
  const files = page.getByTestId('attachments');
  await files.getByRole('button', { name: 'Open notes.md' }).click();
  await expect(files.locator('[data-testid="loose-view"]')).toContainText('the old words');
  await page.getByTestId('mark-read').click();
  await expect(files.getByText('the old words')).toHaveCount(0);
  await files.getByRole('button', { name: 'Open notes.md' }).click();
  await expect(files.locator('[data-testid="loose-view"]')).toContainText('the new words');
});

test('an opened attached file takes the whole row and nothing runs off the page (FT-2010)', async ({ page }) => {
  await open(page, withFiles([attachedWords('notes.md', HASH_A), attachedWords('log.txt', HASH_B)]));
  await page.route('**/api/v1/blob/*', (route) => route.fulfill({ contentType: 'text/plain', body: WIDE_MD }));
  const files = page.getByTestId('attachments');
  for (const name of ['notes.md', 'log.txt']) {
    await files.getByRole('button', { name: `Open ${name}` }).click();
    const card = files.locator(`[data-file="${name}"]`);
    const view = card.getByTestId('loose-view');
    await expect(view).toContainText('end of the wide file');
    const list = await files.locator('ul.files').boundingBox();
    expect(Math.abs((await card.boundingBox())!.width - list!.width)).toBeLessThanOrEqual(1);
    await noOverflowAround(page, view);
    await files.getByRole('button', { name: `Close ${name}` }).click();
  }
});

test('the offline copy does not offer to open a file it cannot fetch (FT-2010)', async ({ page }) => {
  await open(page, withFiles([attachedWords('notes.md', HASH_A)]));
  await expect.poll(() => keptIds(page)).toEqual(['CDX-1']);
  await page.route('**/api/v1/**', (route) => route.abort('failed'));
  await page.reload();
  await page.getByTestId('offline-shelf').getByTestId('offline-article').click();
  const reader = page.getByTestId('offline-reader');
  await expect(reader.getByRole('button', { name: 'Open notes.md' })).toBeDisabled();
  await expect(reader).toContainText('Opening it needs the server.');
});
