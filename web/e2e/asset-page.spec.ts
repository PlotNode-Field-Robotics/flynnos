import { expect, openShell, test } from './fixtures';
import { newState } from './mockapi';
import type { Page } from '@playwright/test';

// An asset's page (FT-2012): edit its fields, and the boxes for hidden ones.
// All data is synthetic.

const field = (name: string, value: unknown) => ({ name, type: 'text', value, prov: 'agent' });

type Asset = { v: string; fields: ReturnType<typeof field>[]; attachments: unknown[] };

async function openAsset(page: Page, type = 'tool', extra: ReturnType<typeof field>[] = [], others: string[] = []) {
  const detail = structuredClone(newState().detail) as Record<string, unknown>;
  detail['AS-1'] = {
    id: 'AS-1',
    kind: 'asset',
    v: 'v:3',
    title: 'Synthetic pump',
    created: 1_760_000_000_000,
    updated: 1_760_000_000_000,
    closed: null,
    provenance: { by: 'desk-a', prov: 'agent' },
    fields: [field('name', 'Synthetic pump'), field('type', type), field('lifecycle', 'in_service'), field('make', 'Synthco'), ...extra],
    parent: null,
    children: [],
    links: [],
    link_choices: [
      { ty: 'about', dir: 'in', says: 'subject of', ends: ['FT'] },
      ...(others.length > 0 ? [{ ty: 'relates', dir: 'out', says: 'relates to', ends: ['FT', 'CDX', 'AS', 'DV'] }] : []),
    ],
    attachments: [],
    history: [],
    asset: { meters: [{ name: 'runtime', unit: 'h', kind: 'counter', value: 12, at: '2026-01-02' }], location: null, log: [], devices: [] },
  };
  const found = others.map((id) => ({ id, kind: id.startsWith('DV') ? 'device' : 'asset', title: `Synthetic ${id}`, status: null, tags: [], updated: 1_760_000_000_000, v: 'v:1', seq: 1 }));
  const state = await openShell(page, '/', { detail, items: [...newState().items, ...found] } as never);
  const asset = (state.detail as Record<string, unknown>)['AS-1'] as Asset;
  await page.goto('/i/AS-1');
  const panel = page.getByTestId('asset-panel');
  const form = panel.getByRole('form', { name: 'Edit asset' });
  return { state, asset, panel, form };
}

/** Answer the command route here; `refuse` answers the first apply with it. */
async function commands(page: Page, refuse?: { status: number; body: object; also?: () => void }) {
  const sent: Record<string, unknown>[] = [];
  let first = refuse;
  await page.route('**/api/v1/command', async (route) => {
    const env = route.request().postDataJSON() as { mode: string; ops?: Record<string, unknown>[] };
    if (env.mode === 'plan') {
      sent.push(...(env.ops ?? []));
      return route.fulfill({ json: { ok: true, plan_id: 'pl-1', preview: [], warnings: [] } });
    }
    if (first) {
      const { status, body, also } = first;
      first = undefined;
      also?.();
      return route.fulfill({ status, json: body });
    }
    return route.fulfill({ json: { ok: true, receipt: 'rc-1' } });
  });
  return sent;
}

const photo = (name: string, size = 10) => ({ name, mimeType: 'image/jpeg', buffer: Buffer.alloc(size, 'x') });

test('an asset is edited on its page; only what changed is sent', async ({ page }) => {
  const { panel, form } = await openAsset(page);
  const sent = await commands(page);
  await expect(panel).toContainText('No place yet');
  await expect(panel).toContainText('12 h');
  await panel.getByRole('button', { name: 'Edit' }).click();
  await expect(form.getByLabel('New serial number')).toHaveValue('');
  await form.getByLabel('Model').fill('M2');
  await form.getByLabel('Make').fill('');
  await form.getByRole('button', { name: 'Save' }).click();
  await expect(panel).toContainText('Saved.');
  expect(sent).toEqual([{ op: 'update', id: 'AS-1', expected_version: 'v:3', set: { model: 'M2' }, unset: ['make'] }]);
});

test('a conflict keeps what was typed and takes the other change for the rest', async ({ page }) => {
  const { asset, panel, form } = await openAsset(page);
  const sent = await commands(page, {
    status: 409,
    body: { error: 'conflict', problems: [] },
    also: () => {
      asset.v = 'v:4';
      asset.fields = [...asset.fields.filter((f) => f.name !== 'make'), field('make', 'Otherco'), field('notes', 'Written elsewhere')];
    },
  });
  await panel.getByRole('button', { name: 'Edit' }).click();
  await form.getByLabel('Model').fill('M2');
  await form.getByRole('button', { name: 'Save' }).click();
  await expect(form.getByRole('alert')).toBeInViewport();
  await expect(form.getByRole('alert')).toContainText('nothing was saved');
  await expect(form.getByLabel('Make')).toHaveValue('Otherco');
  await expect(form.getByLabel('Model')).toHaveValue('M2');
  await form.getByRole('button', { name: 'Save' }).click();
  await expect(panel).toContainText('Saved.');
  // only the typed box is written the second time
  expect(sent[1]).toEqual({ op: 'update', id: 'AS-1', expected_version: 'v:4', set: { model: 'M2' } });
});

test('a new type takes what it cannot have out in the same save, and says so first', async ({ page }) => {
  const { panel, form } = await openAsset(page, 'vehicle', [field('fuel', 'diesel'), field('tire_size', 'synthetic size')]);
  const sent = await commands(page);
  await panel.getByRole('button', { name: 'Edit' }).click();
  await form.getByLabel('Type').selectOption('tool');
  await expect(form).toContainText('removes any stored licence plate and tire size and fuel');
  await form.getByRole('button', { name: 'Save' }).click();
  await expect(panel).toContainText('Saved.');
  expect(sent).toEqual([{ op: 'update', id: 'AS-1', expected_version: 'v:3', set: { type: 'tool' }, unset: ['plate', 'tire_size', 'fuel'] }]);
});

test('a refused save and a bad price are said where they can be seen', async ({ page }) => {
  const { panel, form } = await openAsset(page);
  await commands(page, { status: 422, body: { error: 'refused', problems: [{ message: 'a synthetic reason' }] } });
  await panel.getByRole('button', { name: 'Edit' }).click();
  await form.getByLabel('Price').fill('cheap');
  await form.getByRole('button', { name: 'Save' }).click();
  await expect(form.getByLabel('Price')).toBeFocused();
  await expect(form.getByRole('alert')).toContainText('not an amount');
  await form.getByLabel('Price').fill('100');
  await form.getByRole('button', { name: 'Save' }).click();
  await expect(form.getByRole('alert')).toContainText('a synthetic reason');
  await expect(form.getByRole('alert')).toBeInViewport();
  await expect(form.getByLabel('Price')).toHaveValue('100');
});

test('leaving with an unsaved edit asks first', async ({ page }) => {
  const { panel, form } = await openAsset(page);
  await panel.getByRole('button', { name: 'Edit' }).click();
  await form.getByLabel('Model').fill('M2');
  const asked: string[] = [];
  page.on('dialog', (d) => {
    asked.push(d.message());
    void d.dismiss();
  });
  await page.evaluate(() => {
    history.pushState({}, '', '/settings');
    dispatchEvent(new PopStateEvent('popstate', { state: {} }));
  });
  await expect.poll(() => asked.length).toBeGreaterThan(0);
  await expect(form.getByLabel('Model')).toHaveValue('M2');
});

test('a photo is added, retried, refused for size, and removed', async ({ page }) => {
  const { panel } = await openAsset(page);
  const pick = panel.locator('input[type="file"]');
  await pick.setInputFiles(photo('big.jpg', 26 * 1024 * 1024));
  await expect(panel).toContainText('most a file can be');
  await expect(panel.getByRole('button', { name: 'Retry' })).toHaveCount(0);
  await panel.getByRole('button', { name: 'Dismiss' }).click();
  await expect(panel).not.toContainText('big.jpg');

  let failed = false;
  await page.route('**/api/v1/upload', async (r) => {
    if (failed) return r.fallback();
    failed = true;
    return r.fulfill({ status: 503, json: { error: 'busy' } });
  });
  await pick.setInputFiles(photo('pump.heic'));
  await expect(panel).toContainText('busy with other files');
  await expect(panel).toContainText('cannot be previewed here');
  await panel.getByRole('button', { name: 'Retry' }).click();
  await expect(panel).toContainText('1 file added.');
  const list = panel.getByRole('list', { name: 'Photos and files' });
  await expect(list).toContainText('pump.heic');
  page.on('dialog', (d) => void d.accept());
  await list.getByRole('button', { name: 'Remove pump.heic' }).click();
  await expect(panel).toContainText('pump.heic removed.');
  await expect(list).toHaveCount(0);
});

test('a ticket is linked to an asset and unlinked', async ({ page }) => {
  const { state } = await openAsset(page);
  const area = (page.viewportSize()?.width ?? 0) >= 1100 ? page.locator('[data-ticket-pane]') : page.getByRole('main');
  await area.getByRole('tab', { name: /^Links/ }).click();
  const links = area.getByRole('tabpanel');
  await links.getByTestId('add-link').click();
  const form = links.getByTestId('link-form');
  await form.getByRole('searchbox').fill('ft-1');
  await form.getByRole('button', { name: /FT-1 / }).click();
  await form.getByRole('button', { name: 'Save link' }).click();
  await expect(page.getByTestId('save-note')).toHaveText('Link added.');
  page.on('dialog', (d) => void d.accept());
  await links.getByRole('button', { name: /^Remove link: .*FT-1$/ }).click();
  await expect(page.getByTestId('save-note')).toHaveText('Link removed.');
  const planned = state.commands.filter((c) => c.mode === 'plan').flatMap((c) => c.ops as { op: string }[]);
  expect(planned.map((o) => o.op)).toEqual(['link', 'unlink']);
});

test('an asset is linked to another asset and to a device', async ({ page }) => {
  const { state } = await openAsset(page, 'tool', [], ['AS-2', 'DV-1']);
  const area = (page.viewportSize()?.width ?? 0) >= 1100 ? page.locator('[data-ticket-pane]') : page.getByRole('main');
  await area.getByRole('tab', { name: /^Links/ }).click();
  const links = area.getByRole('tabpanel');
  for (const id of ['AS-2', 'DV-1']) {
    await links.getByTestId('add-link').click();
    const form = links.getByTestId('link-form');
    await form.getByRole('searchbox', { name: 'Ticket, article, asset or device' }).fill(id);
    await form.getByRole('button', { name: new RegExp(id) }).click();
    await form.getByRole('button', { name: 'Save link' }).click();
    await expect(links.getByRole('button', { name: new RegExp(`^Remove link: .*${id}$`) })).toBeVisible();
  }
  const planned = state.commands.filter((c) => c.mode === 'plan').flatMap((c) => c.ops as Record<string, unknown>[]);
  expect(planned).toEqual([
    { op: 'link', from: 'AS-1', type: 'relates', to: 'AS-2' },
    { op: 'link', from: 'AS-1', type: 'relates', to: 'DV-1' },
  ]);
});
