import { expect, openMenu, openShell, test } from './fixtures';
import type { Page } from '@playwright/test';

// The chosen cover of a Codex article (FT-2008): from the article page, pick
// another picture, add a new one, or go back to automatic; the Codex list
// shows it. Runs at desktop and phone width.

const T0 = Date.UTC(2026, 11, 1, 12, 0, 0);

const picture = (name: string, h: string) => ({ name, blob: `blob:sha256:${h.repeat(32)}`, size: 512, mime: 'image/png', at: T0, by: 'desk-a', caption: null, versions: 1, older: [] });

function article() {
  return {
    id: 'CDX-1', kind: 'article', v: 'v:3', title: 'Synthetic meter', created: T0, updated: T0, closed: null,
    provenance: { by: 'desk-a', prov: 'agent' }, fields: [], parent: null, children: [], links: [], history: [],
    article: {
      type: 'reference', area: null, why: null, body: 'Synthetic text.', notes: null, tags: [], need: [], applies: {}, claims: [],
      pinned: false, favorite: false, label: null, cover: null as string | null, files: [picture('front.png', 'cc'), picture('back.png', 'dd')], current: 3,
      versions: [{ v: 3, t: T0, by: 'desk-a', prov: 'agent', what: 'changed', fields: ['body'] }],
    },
  };
}

type Op = { op: string; id?: string; expected_version?: string; filename?: string; blob?: string; set?: { cover: string }; unset?: string[] };

const jpeg = { name: 'new.jpg', mimeType: 'image/jpeg', buffer: Buffer.from([0xff, 0xd8, 0xff, 0xd9]) };

/** The page, the upload, the writes and the list, over one synthetic article. */
async function open(page: Page) {
  const d = article();
  const sent: Op[][] = [];
  await openShell(page, '/');
  // every picture loads, so a card keeps its img
  const png = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgYGD4DwABBAEAX+XDSwAAAABJRU5ErkJggg==', 'base64');
  await page.route('**/api/v1/blob/**', (r) => r.fulfill({ contentType: 'image/png', body: png }));
  await page.route('**/api/v1/items/CDX-1', (r) => r.fulfill({ json: d }));
  await page.route('**/api/v1/upload', (r) => {
    const filename = decodeURIComponent(r.request().headers()['x-flynn-filename'] ?? '');
    return r.fulfill({ json: { ok: true, blob: `blob:sha256:${'ee'.repeat(32)}`, filename } });
  });
  let planned: Op[] = [];
  await page.route('**/api/v1/command', (r) => {
    const env = r.request().postDataJSON() as { mode: string; ops?: Op[] };
    if (env.mode === 'plan') {
      planned = env.ops ?? [];
      return r.fulfill({ json: { plan_id: `pl-${sent.length + 1}`, preview: planned.map((o, i) => ({ i, op: o.op })) } });
    }
    sent.push(planned);
    for (const o of planned) {
      if (o.op === 'attach') d.article.files.push({ ...picture(o.filename!, 'ee'), mime: 'image/jpeg' });
      if (o.set) d.article.cover = o.set.cover;
      if (o.unset) d.article.cover = null;
    }
    d.article.current += 1;
    d.v = `v:${d.article.current}`;
    return r.fulfill({ json: { receipt: `rc-${sent.length}` } });
  });
  // the server's rule (portal_codex.rs card): the cover, else the first picture
  await page.route('**/api/v1/codex', (r) => {
    const hero = d.article.files.find((f) => f.name === d.article.cover) ?? d.article.files[0]!;
    return r.fulfill({
      json: {
        count: 1, waiting_files: 0, removed_files: 0,
        cards: [{ id: d.id, v: d.v, title: d.title, type: 'reference', area: null, why: null, tags: [], pinned: false, favorite: false, updated: T0, by: 'desk-a',
          hero: { hex: hero.blob.slice(-64), name: hero.name, caption: null }, photos: d.article.files.length, pdfs: 0, files: d.article.files.length, claims: [], review: 'unchecked' }],
      },
    });
  });
  await page.goto('/i/CDX-1');
  return { d, sent };
}

test('pick another picture, add a new one, then back to automatic', async ({ page }) => {
  const { d, sent } = await open(page);
  const hero = page.getByTestId('hero');
  const sheet = page.getByTestId('cover-sheet');
  await expect(hero).toHaveAccessibleName('Open front.png larger');
  // the list, then back, all inside the app: no reload from here on
  const toList = async () => (await openMenu(page)).getByRole('link', { name: 'Codex' }).click();
  const cardPicture = page.getByTestId('codex-card').locator('img');
  await toList();
  await expect(cardPicture).toHaveAttribute('src', new RegExp('c{64}'));
  await page.getByTestId('codex-card').click();

  // 1: a picture the article has
  await page.getByTestId('change-picture').click();
  await expect(sheet).toContainText('No Face ID or Touch ID needed');
  await expect(page.getByTestId('cover-auto')).toHaveCount(0);
  await sheet.getByRole('button', { name: 'Use back.png' }).click();
  await expect(sheet).toBeHidden();
  await expect(hero).toHaveAccessibleName('Open back.png larger');

  // 2: a new one; the phone's image.jpg gets a dated name, attached and chosen in one plan
  await page.getByTestId('change-picture').click();
  await page.getByTestId('cover-input').setInputFiles({ name: 'image.jpg', mimeType: 'image/jpeg', buffer: Buffer.from([0xff, 0xd8, 0xff, 0xd9]) });
  await expect(sheet).toBeHidden();
  const [attach, update] = sent.at(-1)!;
  expect(attach!.op).toBe('attach');
  expect(attach!.filename).toMatch(/^photo-\d{4}-\d{2}-\d{2}-\d{6}\.jpg$/);
  expect(update).toMatchObject({ op: 'update', set: { cover: attach!.filename } });
  await expect(hero).toHaveAccessibleName(`Open ${attach!.filename} larger`);

  // the list shows the new one without a reload
  await toList();
  await expect(cardPicture).toHaveAttribute('src', new RegExp('e{64}'));
  await page.getByTestId('codex-card').click();

  // 3: back to automatic
  await page.getByTestId('change-picture').click();
  await page.getByTestId('cover-auto').click();
  await expect(sheet).toBeHidden();
  expect(sent.at(-1)).toMatchObject([{ op: 'update', unset: ['cover'] }]);
  await expect(hero).toHaveAccessibleName('Open front.png larger');
  expect(d.article.cover).toBeNull();
});

test('the open picture also has Use as cover', async ({ page }) => {
  await open(page);
  await page.getByTestId('infobox').getByRole('button', { name: 'Open back.png' }).click();
  await page.getByTestId('use-cover').click();
  await expect(page.getByTestId('hero')).toHaveAccessibleName('Open back.png larger');
});

/** How many requests reached the upload route. */
function uploads(page: Page) {
  const seen: Record<string, string>[] = [];
  page.on('request', (r) => {
    if (r.url().endsWith('/api/v1/upload')) seen.push(r.headers());
  });
  return seen;
}

test('a file that is not a picture is not sent', async ({ page }) => {
  const { sent } = await open(page);
  const seen = uploads(page);
  await page.getByTestId('change-picture').click();
  // the chooser's `accept` does not stop a file put into the field
  await page.getByTestId('cover-input').setInputFiles({ name: 'notes.pdf', mimeType: 'application/pdf', buffer: Buffer.from('%PDF-1.7') });
  await expect(page.getByTestId('cover-msg')).toContainText('not a JPEG, PNG, GIF or WebP');
  await expect(page.getByTestId('cover-add')).toBeEnabled();
  expect(seen).toHaveLength(0);
  expect(sent).toHaveLength(0);
});

for (const [status, error, words] of [
  [415, 'not_a_picture', 'not a JPEG, PNG, GIF or WebP'],
  [507, 'store_full', 'The file store is full'],
] as const) {
  test(`an upload refused as ${error} says so and writes nothing`, async ({ page }) => {
    const { sent } = await open(page);
    const seen = uploads(page);
    await page.route('**/api/v1/upload', (r) => r.fulfill({ status, json: { error } }));
    await page.getByTestId('change-picture').click();
    await page.getByTestId('cover-input').setInputFiles(jpeg);
    await expect(page.getByTestId('cover-msg')).toContainText(words);
    await expect(page.getByTestId('cover-add')).toBeEnabled();
    expect(seen[0]?.['x-flynn-expect']).toBe('picture');
    expect(sent).toHaveLength(0);
    await expect(page.getByTestId('hero')).toHaveAccessibleName('Open front.png larger');
  });
}

/** Hold the next upload until the returned function is called. */
async function holdUpload(page: Page) {
  let release!: () => void;
  const gate = new Promise<void>((done) => (release = done));
  await page.route('**/api/v1/upload', async (r) => {
    await gate;
    await r.fallback();
  });
  return release;
}

test('the article changed while the picture was sent: nothing is saved', async ({ page }) => {
  const { d } = await open(page);
  const release = await holdUpload(page);
  const pinned: (string | undefined)[] = [];
  // the server's answer to a plan pinned to an older version
  await page.route('**/api/v1/command', (r) => {
    const env = r.request().postDataJSON() as { ops?: Op[] };
    pinned.push(env.ops?.find((o) => o.op === 'update')?.expected_version);
    return r.fulfill({ status: 409, json: { error: 'conflict' } });
  });
  await page.getByTestId('change-picture').click();
  const asked = page.waitForRequest('**/api/v1/upload');
  await page.getByTestId('cover-input').setInputFiles(jpeg);
  await asked;
  d.article.current = 4;
  d.v = 'v:4';
  release();
  await expect(page.getByTestId('cover-msg')).toContainText('The page changed meanwhile');
  expect(pinned).toEqual(['v:3']);
  expect(d.article.cover).toBeNull();
});

test('going to another article mid-upload leaves the picture with the first', async ({ page }) => {
  const { d, sent } = await open(page);
  const other = { ...article(), id: 'CDX-2', v: 'v:9', title: 'Synthetic scope' };
  await page.route('**/api/v1/items/CDX-2', (r) => r.fulfill({ json: other }));
  const release = await holdUpload(page);
  await page.getByTestId('change-picture').click();
  const asked = page.waitForRequest('**/api/v1/upload');
  await page.getByTestId('cover-input').setInputFiles(jpeg);
  await asked;
  // what a Back, or a link from a notice, does while the sheet waits
  await page.evaluate(() => {
    history.pushState(null, '', '/i/CDX-2');
    dispatchEvent(new PopStateEvent('popstate'));
  });
  await expect(page.getByRole('heading', { level: 1, name: 'Synthetic scope' })).toBeVisible();
  release();
  await expect.poll(() => sent.length).toBe(1);
  expect(sent[0]).toMatchObject([
    { op: 'attach', id: 'CDX-1', filename: 'new.jpg' },
    { op: 'update', id: 'CDX-1', expected_version: 'v:3', set: { cover: 'new.jpg' } },
  ]);
  expect(d.article.cover).toBe('new.jpg');
});
