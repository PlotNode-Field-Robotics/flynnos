import { expect, openShell, test } from './fixtures';

// The chosen cover of a Codex article (FT-2008): the page shows it as the main
// picture, and the lightbox can choose another.

const T0 = Date.UTC(2026, 11, 1, 12, 0, 0);

const picture = (name: string, h: string) => ({ name, blob: `blob:sha256:${h.repeat(32)}`, size: 512, mime: 'image/png', at: T0, by: 'desk-a', caption: null, versions: 1, older: [] });

const detail = {
  id: 'CDX-1', kind: 'article', v: 'v:3', title: 'Synthetic meter', created: T0, updated: T0, closed: null,
  provenance: { by: 'desk-a', prov: 'agent' }, fields: [], parent: null, children: [], links: [], history: [],
  article: {
    type: 'reference', area: null, why: null, body: 'Synthetic text.', notes: null, tags: [], need: [], applies: {}, claims: [],
    pinned: false, favorite: false, label: null, cover: 'back.png', files: [picture('front.png', 'cc'), picture('back.png', 'dd')], current: 3,
    versions: [{ v: 3, t: T0, by: 'desk-a', prov: 'agent', what: 'changed', fields: ['body'] }],
  },
};

test('the chosen cover is the main picture, and Use as cover saves another', async ({ page }) => {
  const state = await openShell(page, '/i/CDX-1', { detail: { 'CDX-1': structuredClone(detail) } });
  const hero = page.getByTestId('hero');
  await expect(hero).toHaveAccessibleName('Open back.png larger');
  await page.getByTestId('infobox').getByRole('button', { name: 'Open front.png' }).click();
  await page.getByTestId('use-cover').click();
  await expect(hero).toHaveAccessibleName('Open front.png larger');
  expect(JSON.stringify(state.commands)).toContain('"set":{"cover":"front.png"}');
});
