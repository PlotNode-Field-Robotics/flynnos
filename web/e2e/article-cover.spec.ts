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

type Op = { op: string; filename?: string; blob?: string; set?: { cover: string }; unset?: string[] };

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
