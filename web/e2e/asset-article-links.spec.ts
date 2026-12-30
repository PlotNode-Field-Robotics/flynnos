import { expect, openShell, test } from './fixtures';
import { newState } from './mockapi';

// An article's page links assets (FT-2012). All data is synthetic.

test('an asset is linked from an article page, and no other link can be removed there', async ({ page }) => {
  const links: unknown[] = [
    { link: 'ln-9', ty: 'references', dir: 'in', says: 'referenced by', removable: true, id: 'FT-1', kind: 'task', title: 'Synthetic task', status: 'open', closed: false },
  ];
  const detail = structuredClone(newState().detail) as Record<string, unknown>;
  detail['CDX-1'] = {
    id: 'CDX-1',
    kind: 'article',
    v: 'v:1',
    title: 'Synthetic pump notes',
    created: 1_760_000_000_000,
    updated: 1_760_000_000_000,
    closed: null,
    provenance: { by: 'desk-a', prov: 'agent' },
    fields: [],
    parent: null,
    children: [],
    links,
    link_choices: [{ ty: 'relates', dir: 'out', says: 'relates to', ends: ['AS'] }],
    history: [],
    article: { type: 'manual', body: 'Synthetic.', tags: [], need: [], applies: {}, claims: [], files: [], versions: [], pinned: false },
  };
  const state = newState();
  state.items.push({ id: 'AS-1', kind: 'asset', title: 'Synthetic pump', tags: [], updated: 1_760_000_000_000, v: 'v:1', seq: 90 } as never);
  await openShell(page, '/', { detail, items: state.items } as never);
  const sent: { op: string; [k: string]: unknown }[] = [];
  await page.route('**/api/v1/command', async (route) => {
    const env = route.request().postDataJSON() as { mode: string; ops?: typeof sent };
    if (env.mode === 'plan') {
      sent.push(...(env.ops ?? []));
      return route.fulfill({ json: { ok: true, plan_id: 'pl-1', preview: [], warnings: [] } });
    }
    return route.fulfill({ json: { ok: true, receipt: 'rc-1' } });
  });
  await page.goto('/i/CDX-1');
  const main = page.getByRole('main');
  await expect(main.getByRole('button', { name: /^Remove link/ })).toHaveCount(0);
  await expect(main.getByTestId('set-parent')).toHaveCount(0);
  await main.getByTestId('add-link').click();
  const form = main.getByTestId('link-form');
  await form.getByRole('searchbox').fill('pump');
  await form.getByRole('button', { name: /AS-1/ }).click();
  await form.getByRole('button', { name: 'Save link' }).click();
  await expect(main.getByTestId('save-note')).toHaveText('Link added.');
  expect(sent).toEqual([{ op: 'link', from: 'CDX-1', type: 'relates', to: 'AS-1' }]);
});
