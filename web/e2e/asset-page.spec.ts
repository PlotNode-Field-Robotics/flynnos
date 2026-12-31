import { expect, openShell, test } from './fixtures';
import { newRegistry, newState } from './mockapi';
import type { Page } from '@playwright/test';

// An asset's page (FT-2012): edit its fields, and the boxes for hidden ones.
// All data is synthetic.

const field = (name: string, value: unknown) => ({ name, type: 'text', value, prov: 'agent' });

type Asset = { v: string; fields: ReturnType<typeof field>[]; attachments: unknown[] };

/** The mock's registry with the asset kind's two choice lists, as the server sends them. */
function registry() {
  const r = newRegistry();
  r.kinds.push({
    ...r.kinds[0]!,
    name: 'asset',
    prefix: 'AS',
    label: 'Assets',
    singular: 'asset',
    fields: [
      { name: 'type', type: 'select', required: false, options: ['vehicle', 'tool', 'other'] },
      { name: 'lifecycle', type: 'select', required: false, options: ['in_service', 'stored', 'sold'] },
    ],
  });
  return r;
}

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
  const state = await openShell(page, '/', { detail, registry: registry(), items: [...newState().items, ...found] } as never);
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
  // codes are words, and the reading box says what it is
  await expect(page.locator('[data-field="lifecycle"]')).toHaveText('In service');
  await expect(panel.getByText('New reading', { exact: true })).toBeVisible();

  // a lower counter value asks why before it is recorded
  await panel.getByLabel('New reading of runtime').fill('5');
  await panel.getByRole('button', { name: 'Record' }).click();
  await expect(panel.getByRole('alert')).toContainText('lower than the last reading');
  await panel.getByRole('button', { name: 'The counter was reset' }).click();
  await expect(panel.getByRole('alert')).toHaveCount(0);
  expect(sent.splice(0)).toEqual([{ op: 'record_meter', asset: 'AS-1', meter: 'runtime', value: 5, reset: true }]);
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
  expect(sent).toEqual([{ op: 'update', id: 'AS-1', expected_version: 'v:3', set: { type: 'tool' }, unset: ['fuel', 'plate', 'tire_size'] }]);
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
  const { asset } = await openAsset(page);
  // the mock's own link writer does not know `about`, so this test writes it
  const links = (asset as Asset & { links: unknown[] }).links;
  const sent: { op: string; [k: string]: unknown }[] = [];
  await page.route('**/api/v1/command', async (route) => {
    const env = route.request().postDataJSON() as { mode: string; ops?: typeof sent };
    if (env.mode === 'plan') {
      sent.push(...(env.ops ?? []));
      return route.fulfill({ json: { ok: true, plan_id: 'pl-1', preview: [], warnings: [] } });
    }
    if (sent.at(-1)?.op === 'unlink') links.length = 0;
    else links.push({ link: 'ln-1', ty: 'about', dir: 'in', says: 'subject of', removable: true, id: 'FT-1', kind: 'task', title: 'Synthetic task', status: 'open', closed: false });
    return route.fulfill({ json: { ok: true, receipt: 'rc-1' } });
  });
  const area = page.getByRole('main');
  await area.getByRole('tab', { name: /^Links/ }).click();
  const tab = area.getByRole('tabpanel');
  await tab.getByTestId('add-link').click();
  const form = tab.getByTestId('link-form');
  await form.getByRole('searchbox').fill('ft-1');
  await form.getByRole('button', { name: /FT-1 / }).click();
  await form.getByRole('button', { name: 'Save link' }).click();
  await expect(page.getByTestId('save-note')).toHaveText('Link added.');
  page.on('dialog', (d) => void d.accept());
  await tab.getByRole('button', { name: /^Remove link: .*FT-1$/ }).click();
  await expect(page.getByTestId('save-note')).toHaveText('Link removed.');
  expect(sent.map((o) => o.op)).toEqual(['link', 'unlink']);
});

test('a refused link save on an asset is said, not left on Adding', async ({ page }) => {
  await openAsset(page);
  await commands(page, { status: 422, body: { error: 'refused', problems: [{ message: 'a synthetic reason' }] } });
  const area = page.getByRole('main');
  await area.getByRole('tab', { name: /^Links/ }).click();
  const tab = area.getByRole('tabpanel');
  await tab.getByTestId('add-link').click();
  const form = tab.getByTestId('link-form');
  await form.getByRole('searchbox').fill('ft-1');
  await form.getByRole('button', { name: /FT-1 / }).click();
  await form.getByRole('button', { name: 'Save link' }).click();
  await expect(page.getByTestId('save-note')).toContainText('a synthetic reason');
});

test('a new currency alone is judged and never dropped quietly', async ({ page }) => {
  const stored = { name: 'price', type: 'money', value: { amount: '99.00', currency: 'USD' }, prov: 'agent' };
  const { panel, form } = await openAsset(page, 'tool', [stored as never]);
  const sent = await commands(page);
  await panel.getByRole('button', { name: 'Edit' }).click();
  await form.getByLabel('Currency').fill('JPY');
  await form.getByRole('button', { name: 'Save' }).click();
  // yen takes no decimals, so "99.00" is refused out loud
  await expect(form.getByRole('alert')).toContainText('not an amount');
  expect(sent).toEqual([]);
  await form.getByLabel('Price').fill('99');
  await form.getByRole('button', { name: 'Save' }).click();
  await expect(panel).toContainText('Saved.');
  expect(sent).toEqual([{ op: 'update', id: 'AS-1', expected_version: 'v:3', set: { price: { amount: '99', currency: 'JPY' } } }]);
});

test('the answer to a keyboard save is not hidden under the comment box', async ({ page }) => {
  const { panel, form } = await openAsset(page);
  await commands(page, { status: 422, body: { error: 'refused', problems: [{ message: 'a synthetic reason' }] } });
  await panel.getByRole('button', { name: 'Edit' }).click();
  await form.getByLabel('Model').fill('M2');
  await form.getByLabel('Model').press('Enter');
  const note = form.getByRole('alert');
  await expect(note).toContainText('a synthetic reason');
  // on top at its own middle: nothing lies over it
  await expect
    .poll(() =>
      note.evaluate((e) => {
        const r = e.getBoundingClientRect();
        return e.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2));
      }),
    )
    .toBe(true);
});

test('an asset is linked to another asset and to a device', async ({ page }) => {
  const { state } = await openAsset(page, 'tool', [], ['AS-2', 'DV-1']);
  const area = page.getByRole('main');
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

test('a typed VIN is sent alone, for the server to keep the other ids', async ({ page }) => {
  const { panel, form } = await openAsset(page, 'vehicle');
  const sent = await commands(page);
  await panel.getByRole('button', { name: 'Edit' }).click();
  await form.getByLabel('New VIN').fill('SYNTH-VIN-9');
  await form.getByRole('button', { name: 'Save' }).click();
  await expect(panel).toContainText('Saved.');
  expect(sent).toEqual([{ op: 'update', id: 'AS-1', expected_version: 'v:3', set: { external_ids: { vin: 'SYNTH-VIN-9' } } }]);
});

test('after a move to a new place the form is empty, so no second place is made', async ({ page }) => {
  const { panel } = await openAsset(page);
  const sent = await commands(page);
  const move = panel.getByRole('form', { name: 'Move to' });
  await move.getByRole('combobox').selectOption('new');
  await move.getByLabel('Name of the new place').fill('Synthetic shed');
  await move.getByRole('button', { name: 'Move' }).click();
  await expect(move.getByRole('status')).toHaveText('Moved to Synthetic shed.');
  await expect(move.getByRole('button', { name: 'Move' })).toBeDisabled();
  await expect(move.getByLabel('Name of the new place')).toHaveCount(0);
  expect(sent).toEqual([
    { op: 'create', kind: 'place', as: '$place', fields: { name: 'Synthetic shed' } },
    { op: 'locate', asset: 'AS-1', place: '$place' },
  ]);
});

test('a new place typed with the name of a known one moves there instead', async ({ page }) => {
  const { panel } = await openAsset(page, 'tool', [], ['PL-1']);
  const sent = await commands(page);
  const move = panel.getByRole('form', { name: 'Move to' });
  await expect(move.getByRole('combobox').locator('option[value="PL-1"]')).toHaveCount(1);
  await move.getByRole('combobox').selectOption('new');
  await move.getByLabel('Name of the new place').fill('synthetic pl-1');
  await move.getByRole('button', { name: 'Move' }).click();
  await expect(move.getByRole('status')).toHaveText('Moved to Synthetic PL-1.');
  expect(sent).toEqual([{ op: 'locate', asset: 'AS-1', place: 'PL-1' }]);
});

test('the page says whether you or an agent confirmed it', async ({ page }) => {
  const { state, panel } = await openAsset(page);
  await expect(panel.getByTestId('asset-confirmed-by')).toHaveCount(0);
  const asset = (state.detail as Record<string, { asset: Record<string, unknown> }>)['AS-1']!;
  asset.asset.confirmed = { you: false, agent: 'desk-b' };
  await page.reload();
  await expect(panel.getByTestId('asset-confirmed-by')).toHaveText('Confirmed by an agent (desk-b), not by you.');
  asset.asset.confirmed = { you: true, agent: null };
  await page.reload();
  await expect(panel.getByTestId('asset-confirmed-by')).toHaveText('Confirmed by you.');
});

test('a health change on a meter is said in words', async ({ page }) => {
  const { asset, panel } = await openAsset(page);
  const sent = await commands(page);
  (asset as unknown as { asset: { meters: unknown[] } }).asset.meters = [
    { name: 'health', unit: 'text', kind: 'text', value: 'unknown -> up', at: '2026-01-02' },
  ];
  await page.reload();
  await expect(panel.getByTestId('asset-meters')).toContainText('Up (was unknown)');
  await expect(panel.getByTestId('asset-meters')).not.toContainText('->');
  expect(sent).toEqual([]);
});
