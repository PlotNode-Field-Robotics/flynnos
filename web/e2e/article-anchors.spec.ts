import { expect, openShell, test } from './fixtures';

// Where a Codex article's contents links land (FT-2010). Synthetic data.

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

test('a contents link lands its heading below the top bar (FT-2010)', async ({ page }) => {
  await openShell(page, '/i/CDX-1', { detail: { 'CDX-1': article } });
  const heading = page.getByTestId('article-body').getByRole('heading', { name: 'Wiring' });
  await expect(heading).toBeVisible();
  // room after the heading, so the page can scroll it to the top (set from script: the CSP refuses a style tag)
  await page.evaluate(() => (document.querySelector('main')!.style.paddingBottom = '2000px'));
  await heading.evaluate((el) => el.scrollIntoView({ block: 'start' }));
  const bar = (await page.locator('header.topbar').boundingBox())!;
  expect((await heading.boundingBox())!.y).toBeGreaterThanOrEqual(bar.y + bar.height);
});
