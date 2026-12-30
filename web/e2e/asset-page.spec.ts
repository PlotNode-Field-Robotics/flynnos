import { expect, openShell, test } from './fixtures';
import { newState } from './mockapi';

// An asset's page (FT-2012): edit its fields, and the boxes for hidden ones.
// All data is synthetic.

test('an asset is edited on its page; only what changed is sent', async ({ page }) => {
  const detail = structuredClone(newState().detail) as Record<string, unknown>;
  const field = (name: string, value: unknown) => ({ name, type: 'text', value, prov: 'agent' });
  detail['AS-1'] = {
    id: 'AS-1',
    kind: 'asset',
    v: 'v:3',
    title: 'Synthetic pump',
    created: 1_760_000_000_000,
    updated: 1_760_000_000_000,
    closed: null,
    provenance: { by: 'desk-a', prov: 'agent' },
    fields: [field('name', 'Synthetic pump'), field('type', 'tool'), field('lifecycle', 'in_service'), field('make', 'Synthco')],
    parent: null,
    children: [],
    links: [],
    link_choices: [{ ty: 'about', dir: 'in', says: 'subject of', ends: ['FT'] }],
    attachments: [],
    history: [],
    asset: { meters: [{ name: 'runtime', unit: 'h', kind: 'counter', value: 12, at: '2026-01-02' }], location: null, log: [], devices: [] },
  };
  await openShell(page, '/', { detail } as never);
  const sent: Record<string, unknown>[] = [];
  await page.route('**/api/v1/command', async (route) => {
    const env = route.request().postDataJSON() as { mode: string; ops?: Record<string, unknown>[] };
    if (env.mode === 'plan') {
      sent.push(...(env.ops ?? []));
      return route.fulfill({ json: { ok: true, plan_id: 'pl-1', preview: [], warnings: [] } });
    }
    return route.fulfill({ json: { ok: true, receipt: 'rc-1' } });
  });
  await page.goto('/i/AS-1');
  const panel = page.getByTestId('asset-panel');
  await expect(panel).toContainText('No place yet');
  await expect(panel).toContainText('12 h');

  // a lower counter value asks why before it is recorded
  await panel.getByLabel('New reading of runtime').fill('5');
  await panel.getByRole('button', { name: 'Record' }).click();
  await expect(panel.getByRole('alert')).toContainText('lower than the last reading');
  await panel.getByRole('button', { name: 'The counter was reset' }).click();
  await expect(panel.getByRole('alert')).toHaveCount(0);
  expect(sent.splice(0)).toEqual([{ op: 'record_meter', asset: 'AS-1', meter: 'runtime', value: 5, reset: true }]);
  await panel.getByRole('button', { name: 'Edit' }).click();
  const form = panel.getByRole('form', { name: 'Edit asset' });
  await expect(form.getByLabel('New serial number')).toHaveValue('');
  await form.getByLabel('Model').fill('M2');
  await form.getByLabel('Make').fill('');
  await form.getByRole('button', { name: 'Save' }).click();
  await expect(panel).toContainText('Saved.');
  expect(sent).toEqual([{ op: 'update', id: 'AS-1', expected_version: 'v:3', set: { model: 'M2' }, unset: ['make'] }]);
});
